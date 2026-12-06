use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ardia_engine::{
    Adoption, BrowserEngine, EngineBackend, EngineError, EngineEvent, EngineProfileId, EngineTabId,
    EngineWindowId, OpenTab, Rect, Reply, Rgba, TabCommand,
};
use ardia_state::actions::{Action, PageUpdate};
use ardia_state::model::{PageEngine, PageKind};
use ardia_state::windows::{BrowserWindow, WindowKind};
use ardia_state::{BrowserState, ProfileId, TabId, WindowId};
use ardia_ui::UtilityWindowKind;
use serde_json::{Value, json};

use crate::coordinator::{AppCoordinator, Applied, HostedWindow, ShellEffect};

const PROFILE_ATTEMPTS: u32 = 3;
const WINDOW_ATTEMPTS: u32 = 2;
const DEFERRED_ACTIVATE_DEADLINE: std::time::Duration =
    ardia_ui::window::switch_hold::SWITCH_ACTIVATE_AFTER;

#[cfg(test)]
thread_local! {
    static WAKES_SWITCHES_WITHOUT_A_WINDOW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn ticket_for(
    bridge: &mut crate::coordinator::Bridge,
    window_id: &WindowId,
    tab_id: &TabId,
) -> crate::coordinator::TabSwitchTicket {
    if let Some(open) = bridge
        .tab_switches
        .get(window_id)
        .filter(|open| open.tab == *tab_id)
    {
        return open.clone();
    }
    bridge.tab_switch_generation += 1;
    let ticket = crate::coordinator::TabSwitchTicket {
        tab: tab_id.clone(),
        generation: bridge.tab_switch_generation,
        released: false,
    };
    bridge
        .tab_switches
        .insert(window_id.clone(), ticket.clone());
    ticket
}

fn ticket_open(
    bridge: &crate::coordinator::Bridge,
    window_id: &WindowId,
    tab_id: &TabId,
    generation: u64,
) -> bool {
    bridge
        .tab_switches
        .get(window_id)
        .is_some_and(|open| open.tab == *tab_id && open.generation == generation)
}

fn spend_tab_switch(
    bridge: &mut crate::coordinator::Bridge,
    window_id: &WindowId,
    shown: Option<&TabId>,
    latest: Option<&TabId>,
) {
    if bridge
        .tab_switches
        .get(window_id)
        .is_some_and(|open| Some(&open.tab) == shown || Some(&open.tab) != latest)
    {
        bridge.tab_switches.remove(window_id);
    }
}

const PAGE_SLOT_ATTEMPTS: u32 = 3;
const PAGE_SLOT_RETRY_DELAY: Duration = Duration::from_millis(50);

fn is_still_opening(problem: &EngineError) -> bool {
    matches!(problem, EngineError::Failed(message) if message.contains("still opening"))
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SlotTarget {
    pub(crate) frame: Rect,
    pub(crate) holes: Vec<ardia_engine::PageHole>,
}

impl From<Rect> for SlotTarget {
    fn from(frame: Rect) -> Self {
        Self {
            frame,
            holes: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum SlotPlacement {
    #[default]
    Hidden,
    Placed(SlotTarget),
    Pending {
        target: Option<SlotTarget>,
        attempts: u32,
        retry_at: Instant,
    },
}

impl SlotPlacement {
    pub(crate) fn is_visible(&self) -> bool {
        matches!(self, Self::Placed(_))
    }

    pub(crate) fn retry_at(&self) -> Option<Instant> {
        match *self {
            Self::Pending {
                attempts, retry_at, ..
            } if attempts < PAGE_SLOT_ATTEMPTS => Some(retry_at),
            _ => None,
        }
    }

    pub(crate) fn needs_retry(&self) -> bool {
        self.retry_at().is_some()
    }

    pub(crate) fn try_update(
        &mut self,
        target: Option<SlotTarget>,
        now: Instant,
        apply: impl FnOnce(Option<Rect>) -> Result<(), EngineError>,
    ) -> Option<Result<(), EngineError>> {
        let attempts = match self {
            Self::Hidden if target.is_none() => return None,
            Self::Placed(placed) if target.as_ref() == Some(placed) => return None,
            Self::Pending {
                target: pending,
                attempts,
                retry_at,
            } if *pending == target => {
                if *attempts >= PAGE_SLOT_ATTEMPTS || now < *retry_at {
                    return None;
                }
                *attempts
            }
            _ => 0,
        };
        let outcome = apply(target.as_ref().map(|target| target.frame));
        *self = match (&outcome, target) {
            (Ok(()), Some(placed)) => Self::Placed(placed),
            (Ok(()), None) => Self::Hidden,
            (Err(problem), _) if problem.is_gone() || is_still_opening(problem) => Self::Hidden,
            (Err(_), target) => Self::Pending {
                target,
                attempts: attempts.saturating_add(1),
                retry_at: now + PAGE_SLOT_RETRY_DELAY,
            },
        };
        Some(outcome)
    }
}

pub(crate) enum ExpectedProfile {
    Regular(String),
    Private {
        original: ProfileId,
        original_engine: EngineProfileId,
        expected_folder: String,
    },
}

pub(crate) fn contents_background(
    state: &BrowserState,
    window: &WindowId,
    system_dark: bool,
) -> Rgba {
    let treatment = state.theme(window.as_str(), system_dark, false).treatment();
    let base = if treatment.dark {
        ardia_theme::RgbaColor::rgb8(36, 36, 36)
    } else {
        ardia_theme::RgbaColor::WHITE
    };
    let color = treatment
        .content_fill
        .over(treatment.composite(0.5, 0.5, base));
    Rgba {
        r: f64::from(color.r),
        g: f64::from(color.g),
        b: f64::from(color.b),
        a: 1.0,
    }
}

fn apply_contents_background(engine: &dyn BrowserEngine, tab: EngineTabId, color: Rgba) -> bool {
    engine
        .tab_command(
            tab,
            TabCommand::SetContentsBackgroundColor { color: Some(color) },
        )
        .is_ok()
}

fn frame_rect(window: &BrowserWindow, fallback: Rect) -> Rect {
    window
        .frame
        .filter(|frame| frame.is_valid())
        .map_or(fallback, |frame| {
            Rect::new(frame.x, frame.y, frame.width, frame.height)
        })
}

fn little_ardia_frame(saved: [f64; 2]) -> Rect {
    let [width, height] = saved;
    let fallback = ardia_theme::layout::LITTLE_ARDIA_DEFAULT_SIZE;
    let side = |value: f64, default: f32| {
        if value.is_finite() && value > 0.0 {
            value
        } else {
            f64::from(default)
        }
    };
    Rect::new(
        0.0,
        0.0,
        side(width, fallback[0]),
        side(height, fallback[1]),
    )
}

fn utility_kind(kind: WindowKind) -> Option<UtilityWindowKind> {
    match kind {
        WindowKind::Settings => Some(UtilityWindowKind::Settings),
        WindowKind::Import => Some(UtilityWindowKind::Import),
        WindowKind::Onboarding => Some(UtilityWindowKind::Onboarding),
        _ => None,
    }
}

const PRIMARY_TABS_HOLD: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowTabs {
    Started,
    Waiting,
    Unreachable,
}

pub(crate) fn primary_browser_window(state: &BrowserState) -> Option<WindowId> {
    state
        .focus_order
        .iter()
        .find(|id| state.window(id.as_str()).is_some_and(|w| w.kind.has_tabs()))
        .or_else(|| {
            state
                .window_order
                .iter()
                .find(|id| state.window(id.as_str()).is_some_and(|w| w.kind.has_tabs()))
        })
        .cloned()
}

pub fn shown_tabs(state: &BrowserState, window: &BrowserWindow) -> Vec<TabId> {
    let Some(active) = window.active_tab().filter(|tab| {
        state
            .tab(tab.as_str())
            .is_some_and(|t| t.window_id == window.id && !t.live.peek)
    }) else {
        return Vec::new();
    };
    let mut shown = vec![active.clone()];
    if let Some(split) = state.split_of(active.as_str()) {
        for pane in split.tab_ids() {
            if !shown.contains(&pane) && state.tab(pane.as_str()).is_some() {
                shown.push(pane);
            }
        }
    }
    if let Some(peek) = state.shown_peek(window.id.as_str())
        && !shown.contains(&peek.tab_id)
    {
        shown.push(peek.tab_id.clone());
    }
    shown
}

pub fn hidden_pages(state: &BrowserState, window: &BrowserWindow, shown: &[TabId]) -> Vec<TabId> {
    window
        .tab_ids
        .iter()
        .filter(|tab| !shown.contains(tab))
        .filter(|tab| {
            state.tab(tab.as_str()).is_some_and(|t| {
                t.window_id == window.id && crate::tab_lifecycle::keeps_hidden_page(t)
            })
        })
        .cloned()
        .collect()
}

impl AppCoordinator {
    pub(crate) fn reconcile(&self) {
        self.reconcile_in(false);
    }

    pub(crate) fn reconcile_showing_windows_first(&self) {
        self.reconcile_in(true);
    }

    fn reconcile_in(&self, show_windows_first: bool) {
        let Some(engine) = self.engine() else {
            return;
        };
        if !engine.is_started() || self.is_shutting_down() {
            return;
        }
        self.reconcile_runs
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let state = self.store().snapshot();
        let requested = self.bridge.lock().gpui_requested.len();
        let shows_before_tabs = show_windows_first
            && self
                .shows_windows_before_tabs
                .load(std::sync::atomic::Ordering::Acquire);
        let primary_tabs_shown = self
            .first_window_tabs_shown
            .load(std::sync::atomic::Ordering::Acquire);
        let holding_for_primary = !primary_tabs_shown
            && self
                .shows_windows_before_tabs
                .load(std::sync::atomic::Ordering::Acquire);
        let primary = primary_browser_window(&state);
        let only_window = if holding_for_primary {
            primary.as_ref()
        } else {
            None
        };
        self.open_new_windows(&state, &engine, only_window);
        #[cfg(windows)]
        self.hold_wanted_pages();
        if shows_before_tabs && self.bridge.lock().gpui_requested.len() > requested {
            self.windows_waiting_to_show
                .store(true, std::sync::atomic::Ordering::Release);
            self.mark_dirty();
            return;
        }
        self.take_in_strays(&state, &engine);
        self.refresh_profile_bindings(&state);
        self.show_extension_install_notices(&state);
        self.adopt_moved_tabs(&state, &engine);
        self.close_vanished_tabs(&state, &engine);
        self.close_vanished_windows(&state, &engine);
        if crate::webkit::page::set_fraud_warnings(state.settings.webkit_fraud_warnings) {
            log::info!(
                "WebKit fraud warnings are {}",
                if state.settings.webkit_fraud_warnings {
                    "on"
                } else {
                    "off"
                }
            );
        }
        self.reconcile_webkit(&self.store().snapshot());
        let state = self.store().snapshot();
        let mut primary_tabs = None;
        self.bridge.lock().lifecycle.begin_pass();
        for window in state
            .window_order
            .iter()
            .filter_map(|id| state.window(id.as_str()))
        {
            if window.kind.has_tabs() {
                let shown = self.show_window_tabs(&state, window, &engine);
                if primary.as_ref() == Some(&window.id) {
                    primary_tabs = Some(shown);
                }
            }
        }
        self.bridge.lock().lifecycle.end_pass();
        self.note_shown_tabs(&state, ardia_state::store::now_ms());
        self.release_closed_hidden_pages();
        if !primary_tabs_shown && self.primary_tabs_released(primary.is_some(), primary_tabs) {
            self.first_window_tabs_shown
                .store(true, std::sync::atomic::Ordering::Release);
            let state = self.store().snapshot();
            let before = self.bridge.lock().gpui_requested.len();
            self.open_new_windows(&state, &engine, None);
            if self.bridge.lock().gpui_requested.len() > before {
                if shows_before_tabs {
                    self.windows_waiting_to_show
                        .store(true, std::sync::atomic::Ordering::Release);
                }
                self.mark_dirty();
            }
        }
        let state = self.store().snapshot();
        self.apply_tab_settings(&state, &engine);
        self.apply_auto_pip_for(&state, &engine);
        self.apply_video_upscaling(state.settings.video_upscaling, &engine);
        self.apply_pip_close_pauses_video(state.settings.pip_close_pauses_video, &engine);
        self.sync_global_hotkey();
        self.apply_command_scroll_zoom(state.settings.command_scroll_zoom);
        self.apply_mouse_gestures(state.settings.mouse_gestures);
        self.apply_page_scroll_bars(state.settings.page_scroll_bars);
    }

    #[cfg(windows)]
    pub(crate) fn hold_page(&self, window: &WindowId) {
        let native = self.engine().and_then(|engine| {
            let engine_window = self.engine_window(window)?;
            engine
                .native_window_handle(engine_window)
                .ok()
                .map(|native| native.handle().as_ptr() as isize)
        });
        if let Some(native) = native.filter(|native| *native != 0) {
            crate::page_inert::hold(self.weak(), window.clone(), native);
        }
    }

    #[cfg(windows)]
    pub(crate) fn hold_wanted_pages(&self) {
        let wanted: Vec<WindowId> = self
            .bridge
            .lock()
            .page_inert_wanted
            .iter()
            .filter(|window| !crate::page_inert::holds(window))
            .cloned()
            .collect();
        for window in wanted {
            self.hold_page(&window);
        }
    }

    fn primary_tabs_released(&self, has_primary: bool, primary_tabs: Option<WindowTabs>) -> bool {
        match primary_tabs {
            Some(WindowTabs::Started | WindowTabs::Unreachable) => true,
            None if !has_primary => true,
            _ => self.primary_hold_ran_out(),
        }
    }

    fn primary_hold_ran_out(&self) -> bool {
        let (since, first) = {
            let mut held = self.first_window_hold_since.lock();
            let first = held.is_none();
            (*held.get_or_insert_with(std::time::Instant::now), first)
        };
        if first {
            self.later_under(
                "first-window-hold",
                crate::counted::token(),
                PRIMARY_TABS_HOLD,
                |coordinator| coordinator.mark_dirty(),
            );
        }
        let ran_out = since.elapsed() >= PRIMARY_TABS_HOLD;
        if ran_out {
            log::warn!(
                "the first window's tabs didn't start within {} ms; opening the other windows",
                PRIMARY_TABS_HOLD.as_millis()
            );
        }
        ran_out
    }

    fn profile_unreachable(&self, state: &BrowserState, profile: &ProfileId) -> bool {
        let original = if profile.is_incognito() {
            profile.incognito_original()
        } else {
            profile.clone()
        };
        if !state.profiles.contains_key(&original) {
            return true;
        }
        let bridge = self.bridge.lock();
        [profile, &original]
            .into_iter()
            .any(|id| bridge.profile_failures.get(id).copied().unwrap_or(0) >= PROFILE_ATTEMPTS)
    }

    fn open_new_windows(
        &self,
        state: &BrowserState,
        engine: &Arc<dyn BrowserEngine>,
        only_window: Option<&WindowId>,
    ) {
        for window in state
            .window_order
            .iter()
            .filter_map(|id| state.window(id.as_str()))
        {
            if let Some(only) = only_window
                && &window.id != only
            {
                continue;
            }
            if let Some(kind) = utility_kind(window.kind) {
                let fresh = self.bridge.lock().gpui_requested.insert(window.id.clone());
                if fresh {
                    self.effect(ShellEffect::OpenUtility(kind));
                }
                continue;
            }
            if !window.kind.has_tabs() || self.engine_window(&window.id).is_some() {
                continue;
            }
            let failures = self
                .bridge
                .lock()
                .window_failures
                .get(&window.id)
                .copied()
                .unwrap_or(0);
            if failures >= WINDOW_ATTEMPTS {
                continue;
            }
            if engine.app_owns_windows() {
                let retry = {
                    let bridge = self.bridge.lock();
                    bridge
                        .unattached
                        .get(&window.id)
                        .copied()
                        .filter(|_| bridge.gpui.contains_key(&window.id))
                };
                match retry {
                    Some((native, content)) => self.attach_app_window(
                        &window.id,
                        ardia_engine::NativeWindowHandle(native as usize as *mut std::ffi::c_void),
                        content,
                    ),
                    None => self.request_gpui_window(&window.id, window.kind, None),
                }
                continue;
            }
            let fallback = if window.kind == WindowKind::LittleArdia {
                little_ardia_frame(state.settings.little_ardia_size)
            } else {
                self.config.default_frame
            };
            match engine.create_window(frame_rect(window, fallback)) {
                Ok(engine_window) => {
                    self.bridge
                        .lock()
                        .windows
                        .insert(window.id.clone(), engine_window);
                    let native = self.hosted_native_window(engine_window);
                    let fit = native.as_ref().and_then(|native| {
                        crate::window_frames::place(
                            native.handle(),
                            &crate::window_frames::Placement {
                                kind: window.kind,
                                frame: window.frame,
                                display: window.display.as_deref(),
                                little_size: state.settings.little_ardia_size,
                                pointer: window.chrome.link_pointer,
                            },
                        )
                    });
                    self.open_gpui_window(&window.id, window.kind, engine_window);
                    if let Some(native) = native {
                        crate::window_frames::watch(
                            native.handle(),
                            window.id.clone(),
                            window.kind,
                            fit,
                            self.frame_sink(),
                        );
                    }
                }
                Err(problem) => {
                    log::warn!("{} has no engine window: {problem}", window.id);
                    *self
                        .bridge
                        .lock()
                        .window_failures
                        .entry(window.id.clone())
                        .or_default() += 1;
                    if failures + 1 >= WINDOW_ATTEMPTS {
                        self.request_gpui_window(&window.id, window.kind, None);
                    }
                }
            }
        }
    }

    pub(crate) fn open_gpui_window(
        &self,
        window: &WindowId,
        kind: WindowKind,
        engine_window: EngineWindowId,
    ) {
        let host = if self.config.hosts_native_windows {
            self.retain_host(engine_window)
        } else {
            None
        };
        if kind == WindowKind::LittleArdia
            && let Some(native) = self.hosted_native_window(engine_window)
        {
            crate::acted_full_screen::join_full_screen_spaces(native.handle());
        }
        self.request_gpui_window(window, kind, host);
    }

    pub fn attach_app_window(
        &self,
        window: &WindowId,
        native: ardia_engine::NativeWindowHandle,
        content: Rect,
    ) {
        let Some(engine) = self.engine().filter(|engine| engine.app_owns_windows()) else {
            return;
        };
        if self.engine_window(window).is_some() {
            return;
        }
        match engine.attach_app_window(native, Some(content)) {
            Ok(engine_window) => {
                let mut bridge = self.bridge.lock();
                bridge.unattached.remove(window);
                bridge.windows.insert(window.clone(), engine_window);
                drop(bridge);
                #[cfg(windows)]
                self.hold_wanted_pages();
                self.mark_dirty();
            }
            Err(problem) => {
                log::warn!("{window} couldn't take page content: {problem}");
                let mut bridge = self.bridge.lock();
                *bridge.window_failures.entry(window.clone()).or_default() += 1;
                bridge
                    .unattached
                    .insert(window.clone(), (native.as_ptr() as usize as u64, content));
                drop(bridge);
                self.mark_dirty();
            }
        }
    }

    pub fn detach_app_windows(&self) {
        let Some(engine) = self.engine().filter(|engine| engine.app_owns_windows()) else {
            return;
        };
        let windows: Vec<EngineWindowId> = self
            .bridge
            .lock()
            .windows
            .iter()
            .map(|(_, window)| *window)
            .collect();
        for window in windows {
            engine.detach_app_window(window);
        }
    }

    pub(crate) fn frame_sink(&self) -> crate::window_frames::FrameSink {
        let coordinator = self.weak();
        std::rc::Rc::new(move |window, frame, fitted| {
            if let Some(coordinator) = coordinator.upgrade() {
                coordinator.dispatch_quietly(Action::SetWindowFrame {
                    window,
                    frame: Some(frame),
                    maximized: false,
                    fitted,
                });
            }
        })
    }

    pub(crate) fn hosted_native_window(
        &self,
        engine_window: EngineWindowId,
    ) -> Option<ardia_engine::NativeWindow> {
        if !self.config.hosts_native_windows {
            return None;
        }
        self.engine()?.native_window_handle(engine_window).ok()
    }

    fn request_gpui_window(&self, window: &WindowId, kind: WindowKind, host: Option<HostedWindow>) {
        let fresh = {
            let mut bridge = self.bridge.lock();
            !bridge.gpui.contains_key(window) && bridge.gpui_requested.insert(window.clone())
        };
        if fresh {
            self.effect(ShellEffect::OpenBrowserWindow {
                window: window.clone(),
                kind,
                host,
            });
        }
    }

    fn retain_host(&self, engine_window: EngineWindowId) -> Option<HostedWindow> {
        let engine = self.engine()?;
        let _ = self.side()?;
        let native = engine.native_window_handle(engine_window).ok()?;
        let view = engine.window_host_view(engine_window).ok()?;
        let host = HostedWindow {
            window: native.handle().as_ptr() as usize,
            view: view.handle().as_ptr() as usize,
        };
        if host.window == 0 || host.view == 0 {
            return None;
        }
        self.host_engine_window(engine_window, native, view);
        Some(host)
    }

    fn take_in_strays(&self, state: &BrowserState, engine: &Arc<dyn BrowserEngine>) {
        let strays: Vec<(WindowId, EngineTabId)> = self
            .bridge
            .lock()
            .strays
            .iter()
            .map(|(window, tab)| (window.clone(), *tab))
            .collect();
        for (window, stray) in strays {
            if state.window(window.as_str()).is_none() {
                self.forget_stray_rewrite(stray);
                let mut bridge = self.bridge.lock();
                bridge.strays.remove(&window);
                bridge.closing_tabs.insert(stray);
                drop(bridge);
                let _ = engine.close_now(stray);
                continue;
            }
            let Some(engine_window) = self.engine_window(&window) else {
                continue;
            };
            let adoption = engine.adopt_tab(engine_window, stray);
            if matches!(adoption, Ok(Adoption::Busy)) {
                self.mark_dirty();
                continue;
            }
            let placeholder = {
                let mut bridge = self.bridge.lock();
                bridge.strays.remove(&window);
                bridge.placeholders.remove(&window)
            };
            match (adoption, placeholder) {
                (Ok(Adoption::Adopted), Some(placeholder)) => {
                    self.bind_tab(&placeholder, stray, &window);
                    self.apply_stray_rewrite(stray, Some(&placeholder));
                }
                (Ok(Adoption::Adopted), None) => self.apply_stray_rewrite(stray, None),
                _ => {
                    self.forget_stray_rewrite(stray);
                    log::info!(
                        "a private page couldn't move to its private window, so it reloads there"
                    );
                    self.bridge.lock().closing_tabs.insert(stray);
                    let _ = engine.close_now(stray);
                    self.mark_dirty();
                }
            }
        }
    }

    fn adopt_moved_tabs(&self, state: &BrowserState, engine: &Arc<dyn BrowserEngine>) {
        let moved: Vec<(TabId, EngineTabId, WindowId)> = {
            let bridge = self.bridge.lock();
            bridge
                .tabs
                .iter()
                .filter_map(|(tab, engine_tab)| {
                    let listed = state.tab(tab.as_str())?;
                    let home = bridge.tab_homes.get(tab)?;
                    (*home != listed.window_id)
                        .then(|| (tab.clone(), *engine_tab, listed.window_id.clone()))
                })
                .collect()
        };
        for (tab, engine_tab, target) in moved {
            let Some(engine_window) = self.engine_window(&target) else {
                continue;
            };
            match engine.adopt_tab(engine_window, engine_tab) {
                Ok(Adoption::Adopted) => {
                    self.bridge.lock().tab_homes.insert(tab, target);
                }
                Ok(Adoption::Busy) => self.mark_dirty(),
                Ok(Adoption::Refused) | Err(_) => {
                    log::info!(
                        "{tab} couldn't move with its page, so it reloads in its new window"
                    );
                    self.retire_engine_tab(&tab, engine_tab, engine);
                }
            }
        }
    }

    pub(crate) fn retire_engine_tab(
        &self,
        tab: &TabId,
        engine_tab: EngineTabId,
        engine: &Arc<dyn BrowserEngine>,
    ) {
        self.note_shown_tab_closing(engine_tab);
        self.drop_tab_held_prompts(engine_tab);
        self.unbind_tab(tab);
        let confirmed = {
            let mut bridge = self.bridge.lock();
            bridge.closing_tabs.insert(engine_tab);
            bridge.leave_confirmed.remove(&engine_tab)
        };
        let closed = if confirmed {
            engine.close_now(engine_tab)
        } else {
            engine.close(engine_tab)
        };
        if let Err(problem) = closed
            && !problem.is_gone()
        {
            log::warn!("{tab}'s old page didn't close: {problem}");
        }
    }

    fn refresh_profile_bindings(&self, state: &BrowserState) {
        let cleared_settings = {
            let mut bridge = self.bridge.lock();
            let stale: Vec<ProfileId> = bridge
                .profile_keys
                .iter()
                .filter(|(profile, key)| {
                    !profile.is_incognito()
                        && (!state.profiles.contains_key(*profile)
                            || canonical_profile_folder(state, profile)
                                != chromium_profile_folder(key))
                })
                .map(|(profile, _)| profile.clone())
                .collect();
            let mut cleared_settings = false;
            for profile in &stale {
                bridge.bump_profile_generation(profile);
                bridge.forget_native_profile(profile);
                bridge.profile_failures.remove(profile);
                bridge.stale_profile_recoveries.remove(profile);
                bridge.profile_waits.remove(profile);
                bridge.settings_services.forget_profile(profile);
                bridge.new_tab_pages.forget_profile(profile);
                bridge.toolbar_snapshots.retain(|window, _| {
                    state
                        .window(window.as_str())
                        .is_none_or(|listed| &listed.profile_id != profile)
                });
                bridge.pending_restores.retain(|tab, _| {
                    state
                        .tab(tab.as_str())
                        .is_none_or(|listed| &listed.profile_id != profile)
                });
                cleared_settings |= bridge.settings_data.forget_profile(profile);
            }
            if !stale.is_empty() {
                let keep_private =
                    |profile: &ProfileId| !stale.contains(&profile.incognito_original());
                bridge.profiles.retain_private(keep_private);
                let closed_loads: HashSet<_> = bridge
                    .extension_loads
                    .keys()
                    .chain(bridge.extension_watched.iter())
                    .chain(bridge.extension_lists.keys())
                    .filter(|profile| profile.is_incognito() && !keep_private(profile))
                    .cloned()
                    .collect();
                for profile in closed_loads {
                    bridge.forget_extension_load(&profile);
                }
                bridge
                    .profile_keys
                    .retain(|profile, _| !profile.is_incognito() || keep_private(profile));
                bridge
                    .profile_paths
                    .retain(|profile, _| !profile.is_incognito() || keep_private(profile));
                bridge
                    .profile_failures
                    .retain(|profile, _| !profile.is_incognito() || keep_private(profile));
                bridge
                    .profile_waits
                    .retain(|profile, _| !profile.is_incognito() || keep_private(profile));
                bridge.window_profiles.retain(|_, profile| {
                    !stale.contains(profile)
                        && !(profile.is_incognito()
                            && stale.contains(&profile.incognito_original()))
                });
            }
            cleared_settings
        };
        if cleared_settings {
            self.signal.emit(ardia_ui::host_data::HostTopics::SYNC);
        }
    }

    fn close_vanished_tabs(&self, state: &BrowserState, engine: &Arc<dyn BrowserEngine>) {
        let current = self.store().snapshot();
        let gone: Vec<(TabId, EngineTabId)> = {
            let bridge = self.bridge.lock();
            bridge
                .tabs
                .iter()
                .filter(|(tab, _)| {
                    state.tab(tab.as_str()).is_none()
                        || changed_profile(
                            &current,
                            &bridge.profiles,
                            &bridge.profile_keys,
                            tab,
                            bridge.tab_profiles.get(*tab).copied(),
                        )
                })
                .map(|(tab, engine_tab)| (tab.clone(), *engine_tab))
                .collect()
        };
        for (tab, engine_tab) in gone {
            self.retire_engine_tab(&tab, engine_tab, engine);
        }
        let mut bridge = self.bridge.lock();
        bridge.forget_closed_tabs(|tab| state.tab(tab.as_str()).is_some());
        bridge
            .tab_pictures
            .release_unpainted(!state.windows.is_empty());
        bridge.pending_restores.retain(|tab, _| {
            state
                .tab(tab.as_str())
                .is_some_and(|listed| !listed.page.is_asleep())
        });
        bridge
            .closing_rows
            .retain(|tab| state.tab(tab.as_str()).is_some());
        let stale: Vec<TabId> = bridge
            .prompts
            .tabs()
            .into_iter()
            .filter(|tab| state.tab(tab.as_str()).is_none())
            .collect();
        for tab in &stale {
            bridge.prompts.forget_tab(tab);
            bridge.site.forget_tab(tab);
        }
        let ended = bridge
            .translate
            .forget_missing(|tab| state.tab(tab.as_str()).is_some());
        drop(bridge);
        if !ended.is_empty() {
            self.cancel_translations(ended);
        }
    }

    fn reconcile_page_slots(
        &self,
        window: &WindowId,
        engine_window: EngineWindowId,
        live: &[(TabId, EngineTabId)],
        engine: &dyn BrowserEngine,
    ) {
        let now = self.clock_now();
        let (frames, mut placed, holes) = {
            let bridge = self.bridge.lock();
            (
                bridge.page_slots.get(window).cloned().unwrap_or_default(),
                bridge.placed_slots.get(window).cloned().unwrap_or_default(),
                bridge.page_holes.get(window).cloned().unwrap_or_default(),
            )
        };
        let wanted: HashMap<_, _> = frames
            .into_iter()
            .filter_map(|(tab, frame)| {
                live.iter()
                    .find(|(id, _)| id == &tab)
                    .map(|(_, id)| (*id, frame))
            })
            .collect();
        let gone: Vec<_> = placed
            .keys()
            .filter(|tab| !wanted.contains_key(tab))
            .copied()
            .collect();
        for tab in gone {
            let Some(placement) = placed.get_mut(&tab) else {
                continue;
            };
            match placement.try_update(None, now, |frame| {
                engine.set_tab_slot(engine_window, tab, frame, &[])
            }) {
                Some(Ok(())) | None => {}
                Some(Err(problem)) if problem.is_gone() => {}
                Some(Err(problem)) => {
                    log::debug!("{tab} couldn't leave its page slot: {problem}");
                }
            }
            if !placement.is_visible() {
                let mut bridge = self.bridge.lock();
                if bridge.engine_active.get(window) == Some(&tab) {
                    bridge.engine_active.remove(window);
                }
            }
            if *placement == SlotPlacement::Hidden {
                placed.remove(&tab);
            }
        }
        for (state_tab, tab) in live {
            let tab = *tab;
            let Some(frame) = wanted.get(&tab).copied() else {
                continue;
            };
            let tab_holes: Vec<ardia_engine::PageHole> = holes
                .iter()
                .filter(|(cut, _)| cut == state_tab)
                .map(|(_, hole)| *hole)
                .collect();
            let mut placement = placed.get(&tab).cloned().unwrap_or_default();
            let was_visible = placement.is_visible();
            let target = SlotTarget {
                frame,
                holes: tab_holes.clone(),
            };
            match placement.try_update(Some(target), now, |frame| {
                engine.set_tab_slot(engine_window, tab, frame, &tab_holes)
            }) {
                Some(Ok(())) => {
                    if !was_visible {
                        self.touch(window.clone());
                    }
                }
                Some(Err(problem)) if problem.is_gone() => {
                    let mut bridge = self.bridge.lock();
                    if bridge.engine_active.get(window) == Some(&tab) {
                        bridge.engine_active.remove(window);
                    }
                }
                Some(Err(problem)) => {
                    log::debug!("{tab} couldn't take its page slot: {problem}");
                }
                None => {}
            }
            if placement == SlotPlacement::Hidden {
                placed.remove(&tab);
            } else {
                placed.insert(tab, placement);
            }
        }
        let next_retry = placed.values().filter_map(SlotPlacement::retry_at).min();
        let mut bridge = self.bridge.lock();
        if placed.is_empty() {
            bridge.placed_slots.remove(window);
        } else {
            bridge.placed_slots.insert(window.clone(), placed);
        }
        if next_retry.is_none() {
            bridge.page_slot_retries.remove(window);
        }
        drop(bridge);
        if let Some(at) = next_retry {
            self.schedule_page_slot_retry(window, at, now);
        }
    }

    fn schedule_page_slot_retry(&self, window: &WindowId, at: Instant, now: Instant) {
        let should_schedule = {
            let mut bridge = self.bridge.lock();
            if bridge
                .page_slot_retries
                .get(window)
                .is_some_and(|scheduled| *scheduled <= at)
            {
                false
            } else {
                bridge.page_slot_retries.insert(window.clone(), at);
                true
            }
        };
        if !should_schedule {
            return;
        }
        let delay = at.saturating_duration_since(now);
        let retry_window = window.clone();
        let started = self.later_under(
            "ardia-page-slot-retry",
            crate::counted::token(),
            delay,
            move |coordinator| {
                let quitting = coordinator.is_shutting_down();
                let retry = {
                    let mut bridge = coordinator.bridge.lock();
                    if bridge.page_slot_retries.get(&retry_window) != Some(&at) {
                        false
                    } else {
                        bridge.page_slot_retries.remove(&retry_window);
                        bridge
                            .placed_slots
                            .get(&retry_window)
                            .is_some_and(|slots| slots.values().any(SlotPlacement::needs_retry))
                    }
                };
                if retry && !quitting {
                    coordinator.mark_dirty();
                }
            },
        );
        if !started {
            let mut bridge = self.bridge.lock();
            if bridge.page_slot_retries.get(window) == Some(&at) {
                bridge.page_slot_retries.remove(window);
            }
        }
    }

    fn close_vanished_windows(&self, state: &BrowserState, engine: &Arc<dyn BrowserEngine>) {
        let gone: Vec<(WindowId, EngineWindowId)> = {
            let bridge = self.bridge.lock();
            bridge
                .windows
                .iter()
                .filter(|(window, _)| state.window(window.as_str()).is_none())
                .map(|(window, engine_window)| (window.clone(), *engine_window))
                .collect()
        };
        for (window, engine_window) in gone {
            let homed: Vec<TabId> = {
                let bridge = self.bridge.lock();
                bridge
                    .tab_homes
                    .iter()
                    .filter(|(_, home)| **home == window)
                    .map(|(tab, _)| tab.clone())
                    .collect()
            };
            for tab in &homed {
                self.unbind_tab(tab);
            }
            {
                let mut bridge = self.bridge.lock();
                bridge.windows.remove_left(&window);
                bridge
                    .closing_windows
                    .insert(engine_window, crate::counted::token());
                bridge.engine_active.remove(&window);
                bridge.deferred_activate.remove(&window);
                bridge.tab_switches.remove(&window);
                bridge.strip_follow.forget(&window);
                bridge.shown.remove(&window);
                bridge.page_slots.remove(&window);
                bridge.page_holes.remove(&window);
                bridge.placed_slots.remove(&window);
                bridge.page_slot_retries.remove(&window);
                bridge.window_profiles.remove(&window);
                bridge.placeholders.remove(&window);
                bridge.gpui_requested.remove(&window);
                bridge.unattached.remove(&window);
            }
            self.forget_closed_window(&window);
            self.rehome_waiting_links(&window, state, engine);
            if let Err(problem) = engine.close_window(engine_window)
                && !problem.is_gone()
            {
                log::warn!("{window}'s engine window didn't close: {problem}");
            }
            self.forget_hosted(engine_window);
            self.effect(ShellEffect::CloseWindow { window });
        }
        let utilities: Vec<WindowId> = {
            let bridge = self.bridge.lock();
            bridge
                .gpui_requested
                .iter()
                .filter(|window| state.window(window.as_str()).is_none())
                .filter(|window| bridge.windows.by_left(window).is_none())
                .cloned()
                .collect()
        };
        let mut bridge = self.bridge.lock();
        for window in utilities {
            if !bridge.gpui.contains_key(&window) {
                bridge.gpui_requested.remove(&window);
            }
        }
        let open_private = |profile: &ProfileId| {
            state
                .windows
                .values()
                .any(|window| &window.profile_id == profile)
        };
        bridge.profiles.retain_private(open_private);
        bridge
            .profile_keys
            .retain(|profile, _| !profile.is_incognito() || open_private(profile));
        bridge
            .profile_paths
            .retain(|profile, _| !profile.is_incognito() || open_private(profile));
        bridge
            .profile_failures
            .retain(|profile, _| !profile.is_incognito() || open_private(profile));
    }

    fn show_window_tabs(
        &self,
        state: &BrowserState,
        window: &BrowserWindow,
        engine: &Arc<dyn BrowserEngine>,
    ) -> WindowTabs {
        let Some(engine_window) = self.engine_window(&window.id) else {
            return WindowTabs::Waiting;
        };
        let Some(profile) = self.resolve_profile(&window.profile_id) else {
            return if self.profile_unreachable(state, &window.profile_id) {
                WindowTabs::Unreachable
            } else {
                WindowTabs::Waiting
            };
        };
        let set = self.bridge.lock().window_profiles.get(&window.id) != Some(&window.profile_id);
        if set {
            match engine.set_active_profile(engine_window, Some(profile)) {
                Ok(()) => {
                    self.bridge
                        .lock()
                        .window_profiles
                        .insert(window.id.clone(), window.profile_id.clone());
                }
                Err(problem) => {
                    log::warn!("{} couldn't show its profile: {problem}", window.id);
                    if self.handle_stale_profile(
                        engine.as_ref(),
                        profile,
                        &window.profile_id,
                        &problem,
                    ) {
                        return WindowTabs::Waiting;
                    }
                }
            }
        }
        let wanted = shown_tabs(state, window);
        let mut live: Vec<(TabId, EngineTabId)> = Vec::new();
        for tab in &wanted {
            if !self.new_tab_page_ready(state, window, tab) {
                continue;
            }
            if let Some(engine_tab) =
                self.materialize(state, tab, &window.id, engine_window, engine)
            {
                live.push((tab.clone(), engine_tab));
            }
        }
        let app_owned = engine.app_owns_windows();
        if app_owned {
            self.reconcile_page_slots(&window.id, engine_window, &live, engine.as_ref());
        }
        let active = window
            .active_tab()
            .and_then(|tab| live.iter().find(|(shown, _)| shown == tab))
            .map(|(_, engine_tab)| *engine_tab)
            .filter(|tab| {
                !app_owned
                    || self
                        .bridge
                        .lock()
                        .placed_slots
                        .get(&window.id)
                        .is_some_and(|slots| slots.get(tab).is_some_and(SlotPlacement::is_visible))
            });
        let tabs_shown =
            if active.is_some() || window.active_tab().is_none_or(crate::webkit::page::has) {
                WindowTabs::Started
            } else {
                WindowTabs::Waiting
            };
        self.drop_stale_deferral(&window.id, window.active_tab());
        if let Some(engine_tab) = active {
            let (current, already_deferred) = {
                let bridge = self.bridge.lock();
                (
                    bridge.engine_active.get(&window.id).copied(),
                    bridge
                        .deferred_activate
                        .get(&window.id)
                        .is_some_and(|(_, pending, _, _)| *pending == engine_tab),
                )
            };
            if current == Some(engine_tab) {
                let latest = self.latest_active_tab(&window.id);
                let mut bridge = self.bridge.lock();
                bridge.deferred_activate.remove(&window.id);
                spend_tab_switch(
                    &mut bridge,
                    &window.id,
                    window.active_tab(),
                    latest.as_ref(),
                );
            } else if !already_deferred {
                if let Some(previous) = current {
                    self.cancel_scroll_for_engine_tab(previous);
                }
                let now = std::time::Instant::now();
                let can_wake = current.is_some()
                    && window
                        .active_tab()
                        .is_some_and(|tab| self.can_wake_into(&window.id, tab));
                let deferral = window.active_tab().filter(|_| can_wake).and_then(|tab| {
                    self.defer_tab_switch(&window.id, engine_window, engine_tab, tab)
                });
                if let (Some(seq), Some(tab)) = (deferral, window.active_tab()) {
                    self.note_front_tab(&window.id, tab);
                    let window_id = window.id.clone();
                    self.later_under(
                        "ardia-tab-activate",
                        crate::counted::token(),
                        DEFERRED_ACTIVATE_DEADLINE,
                        move |coordinator| {
                            coordinator.flush_deferred_activate(&window_id, Some(seq));
                        },
                    );
                } else {
                    self.bridge.lock().deferred_activate.remove(&window.id);
                    self.activate_engine_tab(
                        &window.id,
                        engine,
                        engine_window,
                        engine_tab,
                        window.active_tab(),
                        current,
                        now,
                    );
                }
            }
        }
        let shown_now: Vec<TabId> = live.iter().map(|(tab, _)| tab.clone()).collect();
        let before = self
            .bridge
            .lock()
            .shown
            .insert(window.id.clone(), shown_now.clone())
            .unwrap_or_default();
        for (tab, engine_tab) in &live {
            if !before.contains(tab) {
                let _ = engine.note_shown(*engine_tab, true);
                let _ = engine.tab_command(*engine_tab, ardia_engine::TabCommand::NoteInShownSlot);
                let _ = engine.tab_command(*engine_tab, ardia_engine::TabCommand::LoadIfNeeded);
            }
        }
        for tab in before.iter().filter(|tab| !shown_now.contains(tab)) {
            let shown_elsewhere = self
                .bridge
                .lock()
                .shown
                .iter()
                .any(|(other, tabs)| *other != window.id && tabs.contains(tab));
            if shown_elsewhere {
                continue;
            }
            self.note_tab_left_screen(tab);
            if let Some(engine_tab) = self.engine_tab(tab) {
                self.cancel_scroll_for_engine_tab(engine_tab);
                if !app_owned {
                    let _ = engine.note_shown(engine_tab, false);
                }
                let _ =
                    engine.tab_command(engine_tab, ardia_engine::TabCommand::ExitExclusiveAccess);
            }
        }
        for tab in hidden_pages(state, window, &wanted) {
            if self.engine_tab(&tab).is_some() {
                continue;
            }
            let first = state
                .tab(tab.as_str())
                .is_some_and(|listed| self.strip_is_empty(state, &window.id, &listed.profile_id));
            if let Some(engine_tab) =
                self.materialize(state, &tab, &window.id, engine_window, engine)
            {
                let _ = engine.note_shown(engine_tab, false);
                self.park_hidden_page(engine_window, engine_tab, first);
            }
        }
        tabs_shown
    }

    #[allow(clippy::too_many_arguments)]
    fn activate_engine_tab(
        &self,
        window_id: &WindowId,
        engine: &Arc<dyn BrowserEngine>,
        engine_window: EngineWindowId,
        engine_tab: EngineTabId,
        active_tab: Option<&TabId>,
        current: Option<EngineTabId>,
        now: std::time::Instant,
    ) {
        self.bridge
            .lock()
            .strip_follow
            .sent(window_id, engine_tab, now);
        match engine.activate_tab(engine_window, engine_tab) {
            Ok(()) => {
                {
                    let mut bridge = self.bridge.lock();
                    let left = current.and_then(|c| bridge.tabs.by_right(&c).cloned());
                    bridge.engine_active.insert(window_id.clone(), engine_tab);
                    if let Some(tab) = active_tab {
                        bridge
                            .strip_follow
                            .switched(window_id, left, tab.clone(), now);
                    }
                }
                let latest = self.latest_active_tab(window_id);
                spend_tab_switch(
                    &mut self.bridge.lock(),
                    window_id,
                    active_tab,
                    latest.as_ref(),
                );
                if let Some(tab) = active_tab {
                    self.note_front_tab(window_id, tab);
                }
            }
            Err(problem) => {
                ardia_telemetry::counts::count("tab_strip_commands_refused");
                log::debug!("{window_id} couldn't show its tab: {problem}")
            }
        }
    }

    fn latest_active_tab(&self, window_id: &WindowId) -> Option<TabId> {
        self.store()
            .snapshot()
            .window(window_id.as_str())
            .and_then(|window| window.active_tab())
            .cloned()
    }

    fn can_wake_into(&self, window_id: &WindowId, tab_id: &TabId) -> bool {
        #[cfg(test)]
        if WAKES_SWITCHES_WITHOUT_A_WINDOW.with(std::cell::Cell::get) {
            return true;
        }
        cfg!(target_os = "macos")
            && self.gpui_window(window_id).is_some()
            && ardia_ui::UiHost::page_frame(self, tab_id).is_some_and(|frame| frame.widget_hidden)
    }

    fn drop_stale_deferral(&self, window_id: &WindowId, active: Option<&TabId>) {
        let mut bridge = self.bridge.lock();
        let stale =
            bridge
                .deferred_activate
                .get(window_id)
                .is_some_and(|(_, _, pending, generation)| {
                    Some(pending) != active
                        || !ticket_open(&bridge, window_id, pending, *generation)
                });
        if !stale {
            return;
        }
        ardia_telemetry::counts::count("tab_switch_stale_deferrals_dropped");
        let Some((_, _, abandoned, generation)) = bridge.deferred_activate.remove(window_id) else {
            return;
        };
        if Some(&abandoned) != active && ticket_open(&bridge, window_id, &abandoned, generation) {
            bridge.tab_switches.remove(window_id);
        }
    }

    pub(crate) fn tab_switch_ticket_for(&self, window_id: &WindowId, tab_id: &TabId) -> u64 {
        if self.latest_active_tab(window_id).as_ref() != Some(tab_id) {
            return 0;
        }
        let mut bridge = self.bridge.lock();
        if bridge.windows.by_left(window_id).is_none() {
            return 0;
        }
        ticket_for(&mut bridge, window_id, tab_id).generation
    }

    pub(crate) fn defer_tab_switch(
        &self,
        window_id: &WindowId,
        engine_window: EngineWindowId,
        engine_tab: EngineTabId,
        tab_id: &TabId,
    ) -> Option<u64> {
        let mut bridge = self.bridge.lock();
        let ticket = ticket_for(&mut bridge, window_id, tab_id);
        if ticket.released {
            ardia_telemetry::counts::count("tab_switch_released_before_deferral");
            return None;
        }
        bridge.deferred_activate.insert(
            window_id.clone(),
            (engine_window, engine_tab, tab_id.clone(), ticket.generation),
        );
        Some(ticket.generation)
    }

    pub(crate) fn release_tab_switch(&self, window_id: &WindowId, tab_id: &TabId, ticket: u64) {
        let deferred = {
            let mut bridge = self.bridge.lock();
            let deferred = bridge.deferred_activate.get(window_id).is_some_and(
                |(_, _, pending, generation)| pending == tab_id && *generation == ticket,
            );
            let Some(open) = bridge
                .tab_switches
                .get_mut(window_id)
                .filter(|open| open.tab == *tab_id && open.generation == ticket)
            else {
                return;
            };
            open.released = true;
            deferred
        };
        if deferred {
            self.flush_deferred_activate(window_id, Some(ticket));
        }
    }

    pub(crate) fn flush_deferred_activate(&self, window_id: &WindowId, expected_seq: Option<u64>) {
        if self.is_shutting_down() {
            return;
        }
        let pending = {
            let mut bridge = self.bridge.lock();
            let Some(entry) = bridge.deferred_activate.get(window_id) else {
                return;
            };
            if expected_seq.is_some_and(|seq| entry.3 != seq) {
                return;
            }
            if !ticket_open(&bridge, window_id, &entry.2, entry.3) {
                bridge.deferred_activate.remove(window_id);
                return;
            }
            let Some((engine_window, engine_tab, tab, _)) =
                bridge.deferred_activate.remove(window_id)
            else {
                return;
            };
            let current = bridge.engine_active.get(window_id).copied();
            if current == Some(engine_tab)
                || bridge.windows.by_left(window_id) != Some(&engine_window)
                || bridge.tabs.by_left(&tab) != Some(&engine_tab)
            {
                return;
            }
            (engine_window, engine_tab, tab, current)
        };
        let state = self.store().snapshot();
        if state
            .window(window_id.as_str())
            .and_then(|window| window.active_tab())
            != Some(&pending.2)
        {
            return;
        }
        let Some(engine) = self.engine() else {
            return;
        };
        self.activate_engine_tab(
            window_id,
            &engine,
            pending.0,
            pending.1,
            Some(&pending.2),
            pending.3,
            std::time::Instant::now(),
        );
    }

    pub(crate) fn forget_engine_profile(&self, engine_profile: EngineProfileId) -> Vec<ProfileId> {
        self.close_blocker_for_profile(engine_profile);
        let state = self.store().snapshot();
        let mut bridge = self.bridge.lock();
        bridge
            .lifecycle
            .profiles
            .orphaned
            .retain(|_, current| *current != engine_profile);
        let forgotten = bridge.profiles.forget_engine(engine_profile);
        for profile in &forgotten {
            bridge.bump_profile_generation(profile);
            bridge.profile_keys.remove(profile);
            if let Some(path) = bridge.profile_paths.remove(profile) {
                bridge.downloads_watched.remove(&path);
            }
            bridge.history_loaded.remove(profile);
            bridge.forget_extension_load(profile);
            bridge.settings_services.forget_profile(profile);
            bridge.settings_data.forget_profile(profile);
            bridge.toolbar_snapshots.retain(|window, _| {
                state
                    .window(window.as_str())
                    .is_none_or(|listed| &listed.profile_id != profile)
            });
            bridge
                .window_profiles
                .retain(|_, current| current != profile);
            bridge.pending_restores.retain(|tab, _| {
                state
                    .tab(tab.as_str())
                    .is_none_or(|listed| &listed.profile_id != profile)
            });
            if state.profiles.contains_key(profile) {
                let raw = state.engine_profile(profile);
                let canonical = chromium_profile_folder(&raw);
                bridge.bookmark_sync.forget_engine(&raw);
                bridge.bookmark_sync.forget_engine(&canonical);
            }
        }
        forgotten
    }

    pub(crate) fn forget_profile_binding(&self, profile: &ProfileId) {
        let state = self.store().snapshot();
        let mut bridge = self.bridge.lock();
        bridge.bump_profile_generation(profile);
        bridge.profiles.forget(profile);
        bridge.profile_keys.remove(profile);
        bridge.profile_paths.remove(profile);
        bridge.profile_waits.remove(profile);
        bridge.profile_failures.remove(profile);
        bridge.stale_profile_recoveries.remove(profile);
        bridge.history_loaded.remove(profile);
        bridge.forget_extension_load(profile);
        bridge.settings_services.forget_profile(profile);
        bridge.settings_data.forget_profile(profile);
        bridge.new_tab_pages.forget_profile(profile);
        bridge.toolbar_snapshots.retain(|window, _| {
            state
                .window(window.as_str())
                .is_none_or(|listed| &listed.profile_id != profile)
        });
        bridge.pending_restores.retain(|tab, _| {
            state
                .tab(tab.as_str())
                .is_none_or(|listed| &listed.profile_id != profile)
        });
        if !profile.is_incognito() {
            let keep_private = |other: &ProfileId| other.incognito_original() != *profile;
            bridge.profiles.retain_private(keep_private);
            let closed_loads: HashSet<_> = bridge
                .extension_loads
                .keys()
                .chain(bridge.extension_watched.iter())
                .chain(bridge.extension_lists.keys())
                .filter(|other| other.is_incognito() && !keep_private(other))
                .cloned()
                .collect();
            for private in closed_loads {
                bridge.forget_extension_load(&private);
            }
            bridge
                .profile_keys
                .retain(|other, _| !other.is_incognito() || keep_private(other));
            bridge
                .profile_paths
                .retain(|other, _| !other.is_incognito() || keep_private(other));
            bridge
                .profile_failures
                .retain(|other, _| !other.is_incognito() || keep_private(other));
            bridge
                .stale_profile_recoveries
                .retain(|other, _| !other.is_incognito() || keep_private(other));
            bridge
                .profile_waits
                .retain(|other, _| !other.is_incognito() || keep_private(other));
            let private_ids: Vec<ProfileId> = state
                .windows
                .values()
                .filter(|window| {
                    window.profile_id.is_incognito() && !keep_private(&window.profile_id)
                })
                .map(|window| window.profile_id.clone())
                .collect();
            for private in &private_ids {
                bridge.bump_profile_generation(private);
            }
            bridge.window_profiles.retain(|_, current| {
                current != profile
                    && !(current.is_incognito() && current.incognito_original() == *profile)
            });
        } else {
            bridge
                .window_profiles
                .retain(|_, current| current != profile);
            bridge.pending_restores.retain(|tab, _| {
                state
                    .tab(tab.as_str())
                    .is_none_or(|listed| &listed.profile_id != profile)
            });
        }
    }

    pub(crate) fn clear_profile_failures(&self, profile: &ProfileId) {
        let mut bridge = self.bridge.lock();
        bridge.profile_failures.remove(profile);
        bridge.stale_profile_recoveries.remove(profile);
        if profile.is_incognito() {
            let original = profile.incognito_original();
            bridge.profile_failures.remove(&original);
            bridge.stale_profile_recoveries.remove(&original);
        }
    }

    pub(crate) fn retry_unmaterialized_tab(&self, tab: &TabId, ignore_cache: bool) {
        let state = self.store().snapshot();
        let Some(listed) = state.tab(tab.as_str()) else {
            return;
        };
        let url = listed
            .live
            .navigation
            .as_deref()
            .filter(|url| !url.is_empty())
            .unwrap_or(listed.url.as_str());
        let closing = {
            let bridge = self.bridge.lock();
            bridge.closing_rows.contains(tab)
                || bridge
                    .windows
                    .by_left(&listed.window_id)
                    .is_some_and(|w| bridge.closing_windows.contains_key(w))
        };
        if listed.page.is_asleep()
            || matches!(listed.page.kind, PageKind::Frozen { .. })
            || ardia_ui::InternalPage::of(url).is_some()
            || self.plugin_page_title(url).is_some()
            || self.is_webkit_page(tab)
            || (self.offers_webkit()
                && ardia_state::engines::tab_engine(&state, tab.as_str())
                    != ardia_state::model::PageEngine::Chromium)
            || closing
        {
            return;
        }
        let shown = state
            .window(listed.window_id.as_str())
            .is_some_and(|window| shown_tabs(&state, window).contains(tab));
        let keeps_hidden = crate::tab_lifecycle::keeps_hidden_page(listed);
        if !shown && !keeps_hidden {
            if url.is_empty() || listed.live.peek {
                return;
            }
            self.dispatch_quietly(Action::UpdatePage {
                tab: tab.clone(),
                update: PageUpdate {
                    url: Some(url.to_owned()),
                    discarded: Some(false),
                    ..PageUpdate::default()
                },
            });
        }
        self.clear_profile_failures(&listed.profile_id);
        {
            let mut bridge = self.bridge.lock();
            if ignore_cache {
                bridge.hard_reload_on_bind.insert(tab.clone());
            } else {
                bridge.hard_reload_on_bind.remove(tab);
            }
        }
        if let Some(engine) = self.engine().filter(|engine| engine.is_started()) {
            if let Some(engine_profile) = self.engine_profile(&listed.profile_id)
                && engine_profile_gone(engine.as_ref(), engine_profile)
            {
                self.recover_stale_engine_profile(engine_profile, &listed.profile_id);
            }
            if listed.profile_id.is_incognito() {
                let original = listed.profile_id.incognito_original();
                if let Some(engine_profile) = self.engine_profile(&original)
                    && engine_profile_gone(engine.as_ref(), engine_profile)
                {
                    self.recover_stale_engine_profile(engine_profile, &original);
                }
            }
        }
        if self.side().is_some() && self.is_started() {
            self.reconcile();
        } else {
            self.mark_dirty();
        }
    }

    pub(crate) fn recover_stale_engine_profile(
        &self,
        engine_profile: EngineProfileId,
        profile: &ProfileId,
    ) {
        if self.engine_profile(profile) != Some(engine_profile) {
            return;
        }
        let state = self.store().snapshot();
        let folder = if profile.is_incognito() {
            profile.as_str().to_owned()
        } else {
            canonical_profile_folder(&state, profile)
        };
        let forgotten = self.forget_engine_profile(engine_profile);
        let exhausted = {
            let mut bridge = self.bridge.lock();
            let attempts = bridge
                .stale_profile_recoveries
                .entry(profile.clone())
                .or_insert(0);
            *attempts += 1;
            let exhausted = *attempts > PROFILE_ATTEMPTS;
            if exhausted {
                bridge.recovering_stale_folders.remove(&folder);
                bridge
                    .profile_failures
                    .insert(profile.clone(), PROFILE_ATTEMPTS);
                for space in &forgotten {
                    bridge
                        .profile_failures
                        .insert(space.clone(), PROFILE_ATTEMPTS);
                }
            } else {
                bridge.recovering_stale_folders.insert(folder);
                bridge.profile_failures.remove(profile);
                for space in &forgotten {
                    bridge.profile_failures.remove(space);
                }
            }
            exhausted
        };
        if exhausted {
            log::warn!(
                "{profile} stopped recovering after {PROFILE_ATTEMPTS} consecutive stale engine profile failures"
            );
            return;
        }
        self.mark_dirty();
    }

    fn note_recovered_stale_profile(&self, folder: &str) {
        if self.bridge.lock().recovering_stale_folders.remove(folder) {
            ardia_telemetry::counts::count("stale_engine_profiles_recovered");
        }
    }

    fn handle_stale_profile(
        &self,
        engine: &dyn BrowserEngine,
        engine_profile: EngineProfileId,
        profile: &ProfileId,
        problem: &EngineError,
    ) -> bool {
        if !matches!(problem, EngineError::UnknownProfile(_))
            && !engine_profile_gone(engine, engine_profile)
        {
            return false;
        }
        self.recover_stale_engine_profile(engine_profile, profile);
        let _ = self.resolve_profile(profile);
        true
    }

    fn shared_loaded_profile(
        &self,
        state: &BrowserState,
        canonical_folder: &str,
        engine: &dyn BrowserEngine,
    ) -> Option<EngineProfileId> {
        let candidate = {
            let bridge = self.bridge.lock();
            bridge.profiles.iter().find_map(|(other, id)| {
                (!other.is_incognito()
                    && state.profiles.contains_key(other)
                    && canonical_profile_folder(state, other) == canonical_folder)
                    .then_some((other.clone(), id))
            })
        };
        if let Some((other, id)) = candidate {
            return match engine.profile_info(id) {
                Ok(info) if !info.destroyed => Some(id),
                Ok(_) => {
                    self.recover_stale_engine_profile(id, &other);
                    None
                }
                Err(problem) => {
                    if problem.is_gone() {
                        self.recover_stale_engine_profile(id, &other);
                    }
                    None
                }
            };
        }
        let orphaned = self
            .bridge
            .lock()
            .lifecycle
            .profiles
            .orphaned
            .get(canonical_folder)
            .copied()?;
        match engine.profile_info(orphaned) {
            Ok(info) if !info.destroyed => Some(orphaned),
            Ok(_) => {
                self.forget_engine_profile(orphaned);
                None
            }
            Err(problem) => {
                if problem.is_gone() {
                    self.forget_engine_profile(orphaned);
                }
                None
            }
        }
    }

    pub(crate) fn resolve_profile(&self, profile: &ProfileId) -> Option<EngineProfileId> {
        let state = self.store().snapshot();
        if !profile.is_incognito() {
            self.refresh_profile_bindings(&state);
        }
        if let Some(known) = self.engine_profile(profile) {
            return Some(known);
        }
        {
            let bridge = self.bridge.lock();
            if bridge.profile_waits.contains_key(profile)
                || bridge.profile_failures.get(profile).copied().unwrap_or(0) >= PROFILE_ATTEMPTS
            {
                return None;
            }
        }
        let engine = self.engine()?;
        let (reply, expected): (Reply<EngineProfileId>, ExpectedProfile) = if profile.is_incognito()
        {
            let original_profile = profile.incognito_original();
            let original_engine = self.resolve_profile(&original_profile)?;
            let expected_folder = self.store().snapshot().engine_profile(&original_profile);
            (
                engine.off_the_record_profile(original_engine),
                ExpectedProfile::Private {
                    original: original_profile,
                    original_engine,
                    expected_folder,
                },
            )
        } else {
            if !state.profiles.contains_key(profile) {
                return None;
            }
            let folder = state.engine_profile(profile);
            let wanted = chromium_profile_folder(&folder);
            let loaded = self
                .shared_loaded_profile(&state, &wanted, engine.as_ref())
                .or_else(|| {
                    engine.default_profile().ok().filter(|id| {
                        engine.profile_info(*id).is_ok_and(|info| {
                            !info.destroyed
                                && std::path::Path::new(&info.path)
                                    .file_name()
                                    .is_some_and(|name| name == wanted.as_str())
                        })
                    })
                });
            if let Some(id) = loaded {
                {
                    let mut bridge = self.bridge.lock();
                    if bridge.profiles.engine_of(profile) != Some(id) {
                        bridge.profile_paths.remove(profile);
                    }
                    bridge.profiles.insert(profile.clone(), id);
                    bridge.profile_keys.insert(profile.clone(), folder);
                    bridge.profile_failures.remove(profile);
                    bridge.lifecycle.profiles.orphaned.remove(&wanted);
                    bridge
                        .lifecycle
                        .profiles
                        .orphaned
                        .retain(|_, current| *current != id);
                }
                self.note_recovered_stale_profile(&wanted);
                self.content_blocker_profile_loaded(profile, id);
                self.note_profile_loaded(profile);
                self.note_profile_reloaded(profile);
                self.page_icons_profile_opened();
                self.sync_user_scripts();
                #[cfg(target_os = "macos")]
                self.fetch_extensions(profile);
                self.push_memory_saver();
                return Some(id);
            }
            self.note_profile_reopening(&wanted);
            (
                engine.load_profile(&wanted),
                ExpectedProfile::Regular(folder),
            )
        };
        let wait_id = {
            let mut bridge = self.bridge.lock();
            bridge.next_profile_wait = bridge.next_profile_wait.wrapping_add(1).max(1);
            let wait_id = bridge.next_profile_wait;
            bridge.profile_waits.insert(profile.clone(), wait_id);
            wait_id
        };
        let me = self.weak();
        let wanted = profile.clone();
        self.spawn(async move {
            let result = reply.await;
            if let Some(me) = me.upgrade() {
                me.profile_ready(&wanted, wait_id, expected, result);
            }
        });
        self.engine_profile(profile)
    }

    pub fn service_profile_dir(&self, profile: &ProfileId) -> Option<String> {
        let engine_profile = self.engine_profile(profile)?;
        let engine = self.engine()?;
        let cached = self.bridge.lock().profile_paths.get(profile).cloned();
        if let Some(path) = cached {
            return match engine.profile_info(engine_profile) {
                Ok(info) if !info.destroyed => Some(path),
                Ok(_) => {
                    self.recover_stale_engine_profile(engine_profile, profile);
                    None
                }
                Err(problem) => {
                    if problem.is_gone() {
                        self.recover_stale_engine_profile(engine_profile, profile);
                    }
                    None
                }
            };
        }
        let info = match engine.profile_info(engine_profile) {
            Ok(info) if !info.destroyed => info,
            Ok(_) => {
                self.recover_stale_engine_profile(engine_profile, profile);
                return None;
            }
            Err(problem) => {
                if problem.is_gone() {
                    self.recover_stale_engine_profile(engine_profile, profile);
                }
                return None;
            }
        };
        if info.path.is_empty() {
            return None;
        }
        self.bridge
            .lock()
            .profile_paths
            .insert(profile.clone(), info.path.clone());
        Some(info.path)
    }

    pub(crate) fn release_if_unreferenced_folder(
        &self,
        folder: &str,
        engine_profile: EngineProfileId,
    ) {
        if !crate::idle_profiles::unloadable(folder) {
            return;
        }
        let state = self.store().snapshot();
        let still_referenced = {
            let bridge = self.bridge.lock();
            bridge.profiles.iter().any(|(_, id)| id == engine_profile)
                || bridge.profile_waits.keys().any(|waiting| {
                    state.profiles.contains_key(waiting)
                        && canonical_profile_folder(&state, waiting) == folder
                })
        };
        if still_referenced {
            return;
        }
        let still_mapped = state
            .profiles
            .keys()
            .any(|other| canonical_profile_folder(&state, other) == folder);
        if still_mapped {
            {
                let mut bridge = self.bridge.lock();
                bridge
                    .lifecycle
                    .profiles
                    .orphaned
                    .insert(folder.to_owned(), engine_profile);
                bridge
                    .lifecycle
                    .profiles
                    .had_pages
                    .insert(folder.to_owned());
            }
            self.wake_lifecycle();
            return;
        }
        let engine = self.engine().filter(|engine| engine.is_started());
        self.release_abandoned_engine_profile(folder, engine_profile, engine.as_deref());
    }

    pub(crate) fn profile_ready(
        &self,
        profile: &ProfileId,
        wait_id: u64,
        expected: ExpectedProfile,
        result: Result<EngineProfileId, EngineError>,
    ) {
        let current_wait = {
            let mut bridge = self.bridge.lock();
            if bridge.profile_waits.get(profile) == Some(&wait_id) {
                bridge.profile_waits.remove(profile);
                true
            } else {
                false
            }
        };
        if !current_wait {
            if let Ok(id) = result
                && let ExpectedProfile::Regular(folder) = &expected
            {
                self.release_if_unreferenced_folder(&chromium_profile_folder(folder), id);
            }
            self.mark_dirty();
            return;
        }
        match result {
            Ok(id) => {
                let current = self.store().snapshot();
                let canonical = match &expected {
                    ExpectedProfile::Regular(folder) => chromium_profile_folder(folder),
                    ExpectedProfile::Private { .. } => profile.as_str().to_owned(),
                };
                if let Some(engine) = self.engine() {
                    let Ok(info) = engine.profile_info(id) else {
                        self.profile_failed(profile, &EngineError::UnknownProfile(id));
                        return;
                    };
                    if info.destroyed {
                        self.profile_failed(profile, &EngineError::UnknownProfile(id));
                        return;
                    }
                    if let ExpectedProfile::Regular(_) = &expected
                        && !info.path.is_empty()
                        && std::path::Path::new(&info.path).file_name()
                            != Some(std::ffi::OsStr::new(canonical.as_str()))
                    {
                        self.profile_failed(
                            profile,
                            &EngineError::failed(format!(
                                "profile path {} does not match {canonical}",
                                info.path
                            )),
                        );
                        return;
                    }
                }
                let valid = {
                    let mut bridge = self.bridge.lock();
                    let still_matches = match &expected {
                        ExpectedProfile::Regular(folder) => {
                            current.profiles.contains_key(profile)
                                && canonical_profile_folder(&current, profile)
                                    == chromium_profile_folder(folder)
                        }
                        ExpectedProfile::Private {
                            original,
                            original_engine,
                            expected_folder,
                        } => {
                            current.profiles.contains_key(original)
                                && canonical_profile_folder(&current, original)
                                    == chromium_profile_folder(expected_folder)
                                && bridge.profiles.engine_of(original) == Some(*original_engine)
                        }
                    };
                    if still_matches {
                        if bridge.profiles.engine_of(profile) != Some(id) {
                            bridge.profile_paths.remove(profile);
                        }
                        bridge.profiles.insert(profile.clone(), id);
                        bridge.profile_failures.remove(profile);
                        bridge.lifecycle.profiles.orphaned.remove(&canonical);
                        bridge
                            .lifecycle
                            .profiles
                            .orphaned
                            .retain(|_, current| *current != id);
                        if let ExpectedProfile::Regular(folder) = &expected {
                            bridge.profile_keys.insert(profile.clone(), folder.clone());
                        }
                    }
                    still_matches
                };
                if !valid {
                    if let ExpectedProfile::Regular(_) = &expected {
                        self.release_if_unreferenced_folder(&canonical, id);
                    }
                    self.mark_dirty();
                    return;
                }
                self.note_recovered_stale_profile(&canonical);
                self.content_blocker_profile_loaded(profile, id);
                self.sync_user_scripts();
                #[cfg(target_os = "macos")]
                if !profile.is_incognito() {
                    self.fetch_extensions(profile);
                }
                if !profile.is_incognito() {
                    self.push_memory_saver();
                }
                self.mark_dirty();
                self.note_profile_loaded(profile);
                self.note_profile_reloaded(profile);
                self.page_icons_profile_opened();
            }
            Err(problem) => {
                if let ExpectedProfile::Private {
                    original,
                    original_engine,
                    ..
                } = &expected
                    && (matches!(problem, EngineError::UnknownProfile(id) if id == *original_engine)
                        || self.engine().is_some_and(|engine| {
                            engine_profile_gone(engine.as_ref(), *original_engine)
                        }))
                {
                    self.recover_stale_engine_profile(*original_engine, original);
                    let _ = self.resolve_profile(original);
                    self.mark_dirty();
                    return;
                }
                self.profile_failed(profile, &problem);
            }
        }
    }

    fn profile_failed(&self, profile: &ProfileId, problem: &EngineError) {
        log::warn!("{profile} didn't load in the engine: {problem}");
        *self
            .bridge
            .lock()
            .profile_failures
            .entry(profile.clone())
            .or_default() += 1;
        self.mark_dirty();
    }

    fn materialize(
        &self,
        state: &BrowserState,
        tab: &TabId,
        window: &WindowId,
        engine_window: EngineWindowId,
        engine: &Arc<dyn BrowserEngine>,
    ) -> Option<EngineTabId> {
        if state
            .tab(tab.as_str())
            .is_some_and(|t| matches!(t.page.kind, PageKind::Frozen { .. }))
        {
            return None;
        }
        if self.materialize_webkit(state, tab) {
            return None;
        }
        if let Some(known) = self.engine_tab(tab) {
            return Some(known);
        }
        {
            let bridge = self.bridge.lock();
            if bridge.pending_restores.contains_key(tab)
                || bridge.closing_rows.contains(tab)
                || bridge.placeholders.get(window) == Some(tab)
            {
                return None;
            }
        }
        let listed = state.tab(tab.as_str())?;
        let candidate_url = listed
            .live
            .navigation
            .as_deref()
            .filter(|url| !url.is_empty())
            .unwrap_or(&listed.url);
        if self.plugins_discovering()
            && ardia_ui::InternalPage::of(candidate_url).is_none()
            && ardia_ui::plugins::overlays::plugin_page_name(candidate_url).is_some()
        {
            return None;
        }
        let profile = self.resolve_profile(&listed.profile_id)?;
        let restore = listed
            .page
            .pending_restore()
            .filter(|_| !listed.is_incognito())
            .map(str::to_owned);
        if let Some(key) = restore {
            self.restore_through_engine(tab, &key, &listed.profile_id, engine);
            return None;
        }
        if self.restore_saved_history(listed, engine) {
            return None;
        }
        if self.engine_profile(&listed.profile_id) != Some(profile) {
            let _ = self.resolve_profile(&listed.profile_id);
            return None;
        }
        let url = listed
            .live
            .navigation
            .clone()
            .unwrap_or_else(|| listed.url.clone());
        let internal = ardia_ui::InternalPage::of(&url);
        let plugin_page = self
            .plugin_page_title(&url)
            .filter(|_| internal.is_none())
            .map(|title| (url.clone(), title));
        let url = if internal.is_some() || plugin_page.is_some() {
            String::new()
        } else {
            ardia_state::omnibox::url::to_engine_url(&url)
        };
        match engine.open_tab(
            engine_window,
            OpenTab {
                url,
                profile,
                foreground: false,
            },
        ) {
            Ok(engine_tab) => {
                self.bind_tab_in(tab, engine_tab, window, Some(profile));
                self.note_page_opened(listed);
                self.tag_for_restore(tab, engine_tab, &listed.profile_id, engine);
                if let Some(page) = internal {
                    self.show_internal_page(tab, &page);
                }
                if let Some((url, title)) = plugin_page {
                    self.show_plugin_page(tab, &url, title);
                }
                Some(engine_tab)
            }
            Err(problem) => {
                log::warn!("{tab} couldn't open its page: {problem}");
                self.handle_stale_profile(engine.as_ref(), profile, &listed.profile_id, &problem);
                None
            }
        }
    }

    pub(crate) fn begin_restore(&self, tab: &TabId) -> u64 {
        let mut bridge = self.bridge.lock();
        bridge.next_restore += 1;
        let generation = bridge.next_restore;
        bridge.pending_restores.insert(tab.clone(), generation);
        generation
    }

    fn restore_through_engine(
        &self,
        tab: &TabId,
        key: &str,
        profile: &ProfileId,
        engine: &Arc<dyn BrowserEngine>,
    ) {
        let Some(folder) = self.service_profile_dir(profile) else {
            return;
        };
        let generation = self.begin_restore(tab);
        let reply = engine.call_service(
            "ac_tab_restore_take",
            &folder,
            &json!({ "key": key, "keep": true }).to_string(),
        );
        let engine = engine.clone();
        let me = self.weak();
        let tab = tab.clone();
        self.spawn(async move {
            let saved = reply.await.ok();
            let entry = saved
                .as_ref()
                .and_then(|reply| reply.get("entry"))
                .and_then(Value::as_i64);
            if let Some(me) = me.upgrade()
                && me.finish_restore(&tab, generation, saved)
                && let Some(entry) = entry
            {
                let _ = engine
                    .call_service(
                        "ac_tab_restore_forget",
                        &folder,
                        &json!({ "entry": entry }).to_string(),
                    )
                    .await;
            }
        });
    }

    pub(crate) fn finish_restore(
        &self,
        tab: &TabId,
        generation: u64,
        saved: Option<Value>,
    ) -> bool {
        {
            let mut bridge = self.bridge.lock();
            if bridge.pending_restores.get(tab).copied() != Some(generation) {
                return false;
            }
            bridge.pending_restores.remove(tab);
        }
        let state = self.store().snapshot();
        let (Some(listed), Some(engine)) = (state.tab(tab.as_str()), self.engine()) else {
            return false;
        };
        if matches!(listed.page.kind, PageKind::Asleep | PageKind::Frozen { .. })
            || self.engine_tab(tab).is_some()
            || !engine.is_started()
        {
            return false;
        }
        let (Some(engine_window), Some(profile)) = (
            self.engine_window(&listed.window_id),
            self.engine_profile(&listed.profile_id),
        ) else {
            self.mark_dirty();
            return false;
        };
        let state_text = saved
            .as_ref()
            .and_then(|value| value.get("state"))
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty());
        let into_empty_strip = self.strip_is_empty(&state, &listed.window_id, &listed.profile_id);
        let reopening = listed.page.pending_restore().is_some();
        let restored = match state_text {
            Some(text) => match engine.restore_tab(engine_window, Some(text), profile, false) {
                Ok(tab) => tab,
                Err(problem) => {
                    log::warn!("{tab} couldn't restore its saved page: {problem}");
                    if self.handle_stale_profile(
                        engine.as_ref(),
                        profile,
                        &listed.profile_id,
                        &problem,
                    ) {
                        return false;
                    }
                    None
                }
            },
            None => None,
        };
        if let Some(engine_tab) = restored {
            let _ = engine.tab_command(engine_tab, ardia_engine::TabCommand::LoadIfNeeded);
        }
        let navigation = listed.live.navigation.clone().filter(|url| !url.is_empty());
        let internal = ardia_ui::InternalPage::of(navigation.as_deref().unwrap_or(&listed.url));
        let plugin_page = internal
            .is_none()
            .then(|| navigation.clone().unwrap_or_else(|| listed.url.clone()))
            .and_then(|url| self.plugin_page_title(&url).map(|title| (url, title)));
        let navigation = navigation.filter(|_| internal.is_none() && plugin_page.is_none());
        if !reopening && saved.is_some() && internal.is_none() && plugin_page.is_none() {
            ardia_telemetry::counts::count(if restored.is_some() {
                crate::saved_history::LAUNCH_HISTORY_RESTORED
            } else {
                crate::saved_history::LAUNCH_HISTORY_MISSING
            });
        }
        let engine_tab = match restored {
            Some(engine_tab) => {
                if let Some(url) = navigation.as_deref() {
                    let target = ardia_state::omnibox::url::to_engine_url(url);
                    if let Err(problem) = engine.load_url(engine_tab, &target, true) {
                        log::warn!("{tab} couldn't load {url} after it was restored: {problem}");
                    }
                }
                Some(engine_tab)
            }
            None => match engine.open_tab(
                engine_window,
                OpenTab {
                    url: match (&internal, &plugin_page) {
                        (None, None) => ardia_state::omnibox::url::to_engine_url(
                            &navigation.unwrap_or_else(|| listed.url.clone()),
                        ),
                        _ => String::new(),
                    },
                    profile,
                    foreground: false,
                },
            ) {
                Ok(engine_tab) => Some(engine_tab),
                Err(problem) => {
                    log::warn!("{tab} couldn't reopen its page: {problem}");
                    self.handle_stale_profile(
                        engine.as_ref(),
                        profile,
                        &listed.profile_id,
                        &problem,
                    );
                    None
                }
            },
        };
        if let Some(engine_tab) = engine_tab {
            self.bind_tab(tab, engine_tab, &listed.window_id);
            let hidden = state
                .window(listed.window_id.as_str())
                .is_none_or(|window| !shown_tabs(&state, window).contains(tab));
            if hidden {
                let _ = engine.note_shown(engine_tab, false);
                self.park_hidden_page(
                    engine_window,
                    engine_tab,
                    into_empty_strip && restored.is_none(),
                );
            }
            self.tag_for_restore(tab, engine_tab, &listed.profile_id, &engine);
            if reopening && internal.is_none() && plugin_page.is_none() {
                self.bridge
                    .lock()
                    .lifecycle
                    .reopening
                    .insert(tab.clone(), crate::counted::token());
            }
            if let Some(page) = internal.as_ref() {
                self.show_internal_page(tab, page);
            }
            if let Some((url, title)) = plugin_page {
                self.show_plugin_page(tab, &url, title);
            }
        }
        self.mark_dirty();
        restored.is_some()
    }

    pub(crate) fn note_reopened_page(&self, event: &EngineEvent) {
        let (EngineEvent::UrlChanged {
            tab: engine_tab, ..
        }
        | EngineEvent::NavigationStateChanged {
            tab: engine_tab, ..
        }) = event
        else {
            return;
        };
        let Some(tab) = self.state_tab(*engine_tab) else {
            return;
        };
        if !self.bridge.lock().lifecycle.reopening.contains_key(&tab) {
            return;
        }
        let Some(info) = self
            .engine()
            .and_then(|engine| engine.tab_info(*engine_tab).ok())
        else {
            return;
        };
        if info.url.is_empty() || ardia_state::tabs::is_blank_address(&info.url) {
            return;
        }
        let Some(consent) = self.bridge.lock().lifecycle.reopening.remove(&tab) else {
            return;
        };
        ardia_telemetry::counts::add_for(consent.as_ref(), "reopened_pages", 1);
        if info.can_go_back {
            ardia_telemetry::counts::add_for(consent.as_ref(), "reopened_pages_with_back", 1);
        }
    }

    fn tag_for_restore(
        &self,
        tab: &TabId,
        engine_tab: EngineTabId,
        profile: &ProfileId,
        engine: &Arc<dyn BrowserEngine>,
    ) {
        if profile.is_incognito() {
            return;
        }
        self.bridge
            .lock()
            .lifecycle
            .history_bound
            .insert(tab.clone());
        let Ok(info) = engine.tab_info(engine_tab) else {
            return;
        };
        let Some(folder) = self.service_profile_dir(profile) else {
            return;
        };
        let reply = engine.call_service(
            "ac_tab_restore_tag",
            &folder,
            &json!({ "tab": info.tab_id, "key": tab.as_str() }).to_string(),
        );
        self.spawn(async move {
            if let Err(problem) = reply.await {
                log::debug!("the page couldn't be tagged for reopening: {problem}");
            }
        });
    }

    pub(crate) fn bind_tab(&self, tab: &TabId, engine_tab: EngineTabId, window: &WindowId) {
        self.bind_tab_in(tab, engine_tab, window, None);
    }

    pub(crate) fn bind_tab_in(
        &self,
        tab: &TabId,
        engine_tab: EngineTabId,
        window: &WindowId,
        known_profile: Option<EngineProfileId>,
    ) {
        let state = self.store().snapshot();
        let engine = self.engine();
        let listed = state.tab(tab.as_str());
        let resuming = listed.is_some_and(|tab| crate::media::can_resume_discarded_page(tab));
        let native = if known_profile.is_none() || resuming {
            engine
                .as_ref()
                .and_then(|engine| engine.tab_info(engine_tab).ok())
        } else {
            None
        };
        let profile = known_profile
            .or_else(|| native.as_ref().and_then(|info| info.profile))
            .or_else(|| self.bridge.lock().profiles.engine_of(&listed?.profile_id));
        let (replaced, woke) = {
            let mut bridge = self.bridge.lock();
            let prev = bridge.tabs.by_left(tab).copied();
            bridge.tabs.insert(tab.clone(), engine_tab);
            bridge.tab_homes.insert(tab.clone(), window.clone());
            match profile {
                Some(profile) => {
                    bridge.tab_profiles.insert(tab.clone(), profile);
                    let epoch = bridge.profiles.epoch(profile);
                    bridge
                        .tab_engine_profiles
                        .insert(tab.clone(), (profile, epoch));
                }
                None => {
                    bridge.tab_profiles.remove(tab);
                    bridge.tab_engine_profiles.remove(tab);
                }
            }
            let fresh = prev != Some(engine_tab);
            if fresh {
                bridge.engine_new_tabs.remove(tab);
            }
            let replaced = prev.is_some() && fresh;
            let woke = fresh
                && resuming
                && native
                    .as_ref()
                    .is_some_and(|info| !info.closed && !info.discarded);
            let applied = bridge.applied.entry(tab.clone()).or_default();
            if woke {
                applied.asleep = false;
            }
            let confirmed_open = native
                .as_ref()
                .is_some_and(|info| info.tab_id > 0 && !info.closed);
            if confirmed_open
                && let Some(listed) = listed
                && profile.is_some()
                && bridge.profiles.engine_of(&listed.profile_id) == profile
                && state
                    .window(listed.window_id.as_str())
                    .is_some_and(|w| shown_tabs(&state, w).contains(tab))
            {
                bridge.stale_profile_recoveries.remove(&listed.profile_id);
            }
            bridge.pending_restores.remove(tab);
            if replaced || woke {
                bridge.media.waiting_for_wake.remove(tab);
            }
            if fresh
                && resuming
                && native
                    .as_ref()
                    .is_some_and(|info| info.discarded && !info.closed)
            {
                bridge.media.waiting_for_wake.insert(tab.clone());
            }
            (replaced, woke)
        };
        if replaced {
            self.end_upload_arms_for_unbound_tab(tab);
            self.clear_page_media(tab);
            self.drop_page_requests(tab, false);
        }
        if let Some(engine) = engine.as_ref()
            && self.backend() == EngineBackend::Mac
        {
            let color = contents_background(&state, window, self.system_dark());
            let applied = apply_contents_background(engine.as_ref(), engine_tab, color);
            if let Some(settings) = self.bridge.lock().applied.get_mut(tab) {
                settings.contents_background = applied.then_some(color);
            }
            if applied {
                ardia_telemetry::counts::count("tab_loading_backdrops_applied");
            }
        }
        self.replay_asks_held_for(engine_tab);
        self.note_tab_had_page(tab);
        self.dispatch_quietly(Action::UpdatePage {
            tab: tab.clone(),
            update: PageUpdate {
                engine_tab_id: Some(Some(engine_tab.to_string())),
                discarded: woke.then_some(false),
                ..PageUpdate::default()
            },
        });
        if let Some(engine) = engine {
            let _ = engine.tab_command(engine_tab, TabCommand::DeliverHeldPageMessages);
        }
        self.flush_hard_reload(tab, engine_tab, true);
        self.mark_dirty();
    }

    pub(crate) fn flush_hard_reload(
        &self,
        tab: &TabId,
        engine_tab: EngineTabId,
        defer_if_opening: bool,
    ) {
        if !self.bridge.lock().hard_reload_on_bind.contains(tab) {
            return;
        }
        let Some(engine) = self.engine() else {
            return;
        };
        if self.engine_tab(tab) != Some(engine_tab) {
            return;
        }
        match engine.reload_ignoring_cache(engine_tab) {
            Ok(()) => {
                self.bridge.lock().hard_reload_on_bind.remove(tab);
            }
            Err(EngineError::Failed(message))
                if defer_if_opening && message.contains("still opening") => {}
            Err(problem) if problem.is_gone() => {}
            Err(problem) => {
                self.bridge.lock().hard_reload_on_bind.remove(tab);
                log::warn!("{tab} couldn't hard reload after materializing: {problem}");
            }
        }
    }

    fn cancel_scroll_for_engine_tab(&self, engine_tab: EngineTabId) {
        #[cfg(target_os = "macos")]
        {
            let Some(side) = self.side() else {
                return;
            };
            let handle = side
                .borrow()
                .views
                .get(&engine_tab)
                .map(|view| view.handle().0.cast_const());
            if let Some(handle) = handle {
                unsafe {
                    crate::scroll_phase::cancel_for_ancestor_view_ptr(handle);
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = engine_tab;
    }

    pub(crate) fn unbind_tab(&self, tab: &TabId) {
        let engine_tab = {
            let mut bridge = self.bridge.lock();
            let engine_tab = bridge.tabs.remove_left(tab);
            bridge.engine_new_tabs.remove(tab);
            bridge.tab_homes.remove(tab);
            bridge.tab_profiles.remove(tab);
            bridge.tab_engine_profiles.remove(tab);
            bridge.applied.remove(tab);
            bridge.media.waiting_for_wake.remove(tab);
            bridge.icon_themes.remove(tab);
            bridge.icon_urls.remove(tab);
            bridge.favicon_pages.remove(tab);
            bridge.readers.remove(tab);
            bridge.devtools_open.remove(tab);
            bridge.pending_restores.remove(tab);
            for shown in bridge.shown.values_mut() {
                shown.retain(|known| known != tab);
            }
            if let Some(engine_tab) = engine_tab {
                bridge
                    .engine_active
                    .retain(|_, active| *active != engine_tab);
                bridge
                    .deferred_activate
                    .retain(|_, (_, active, _, _)| *active != engine_tab);
                bridge.placed_slots.retain(|_, slots| {
                    slots.remove(&engine_tab);
                    !slots.is_empty()
                });
            }
            bridge.tab_switches.retain(|_, open| open.tab != *tab);
            engine_tab
        };
        if engine_tab.is_some() {
            self.clear_page_media(tab);
            self.drop_page_requests(tab, false);
        }
        self.end_captures_of_tab(tab);
        if let Some(engine_tab) = engine_tab {
            self.cancel_scroll_for_engine_tab(engine_tab);
            self.drop_tab_held_prompts(engine_tab);
            if let Some(side) = self.side() {
                let (view, devtools) = {
                    let mut side = side.borrow_mut();
                    (
                        side.views.remove(&engine_tab),
                        side.devtools.remove(&engine_tab),
                    )
                };
                drop((view, devtools));
            }
        }
        if engine_tab.is_some() {
            self.end_upload_arms_for_unbound_tab(tab);
        }
        if engine_tab.is_some() && self.store().snapshot().tab(tab.as_str()).is_some() {
            self.dispatch_quietly(Action::UpdatePage {
                tab: tab.clone(),
                update: PageUpdate {
                    engine_tab_id: Some(None),
                    loading: Some(false),
                    ..PageUpdate::default()
                },
            });
        }
    }

    pub(crate) fn duplicate_in_engine(&self, source: &TabId, copy: &TabId) {
        let state = self.store().snapshot();
        let Some(listed) = state.tab(copy.as_str()) else {
            return;
        };
        let source =
            ardia_state::pin_share::holder_of_page(state.tab(source.as_str()).map(|t| &**t))
                .unwrap_or(source);
        if self.page_engine_of(&state, copy) == PageEngine::Webkit {
            if !listed.is_incognito() {
                crate::webkit::page::copy_history(
                    copy,
                    source,
                    &state.engine_profile(&listed.profile_id),
                );
            }
            return;
        }
        let Some(engine) = self.engine() else {
            return;
        };
        let live = ardia_state::pin_share::live_page_of(&state, source);
        let (Some(source_tab), Some(engine_window), Some(profile)) = (
            self.engine_tab(&live),
            self.engine_window(&listed.window_id),
            self.engine_profile(&listed.profile_id),
        ) else {
            return;
        };
        match engine.duplicate_tab(engine_window, source_tab, profile, false) {
            Ok(Some(engine_tab)) => {
                self.bind_tab_in(copy, engine_tab, &listed.window_id, Some(profile))
            }
            Ok(None) => log::debug!("the engine didn't copy {source}'s history"),
            Err(problem) => log::warn!("{source} couldn't be copied: {problem}"),
        }
    }

    fn apply_tab_settings(&self, state: &BrowserState, engine: &Arc<dyn BrowserEngine>) {
        let mapped: Vec<(TabId, EngineTabId, Applied)> = {
            let bridge = self.bridge.lock();
            bridge
                .tabs
                .iter()
                .map(|(tab, engine_tab)| {
                    (
                        tab.clone(),
                        *engine_tab,
                        bridge.applied.get(tab).copied().unwrap_or_default(),
                    )
                })
                .collect()
        };
        let shown: HashSet<TabId> = self
            .bridge
            .lock()
            .shown
            .values()
            .flatten()
            .cloned()
            .collect();
        let system_dark = self.system_dark();
        let mut backgrounds = HashMap::new();
        for (tab, engine_tab, applied) in mapped {
            let Some(listed) = state.tab(tab.as_str()) else {
                continue;
            };
            let mut next = applied;
            if self.backend() == EngineBackend::Mac {
                let color = *backgrounds
                    .entry(&listed.window_id)
                    .or_insert_with(|| contents_background(state, &listed.window_id, system_dark));
                if applied.contents_background != Some(color)
                    && apply_contents_background(engine.as_ref(), engine_tab, color)
                {
                    next.contents_background = Some(color);
                }
            }
            let silenced = ardia_state::mute::silenced(state, listed);
            if silenced != applied.muted && engine.set_muted(engine_tab, silenced).is_ok() {
                next.muted = silenced;
            }
            if (listed.zoom - applied.zoom).abs() > 1e-6
                && engine.set_zoom(engine_tab, listed.zoom).is_ok()
            {
                next.zoom = listed.zoom;
            }
            let pinned = listed.is_pinned();
            if pinned != applied.pinned
                && let Some(engine_window) = self.engine_window(&listed.window_id)
            {
                let index = state
                    .profile_index(&listed.window_id, &listed.profile_id, &tab)
                    .unwrap_or(0);
                if engine
                    .place_tab(engine_window, engine_tab, index as i32, pinned)
                    .is_ok()
                {
                    next.pinned = pinned;
                }
            }
            let asleep = matches!(listed.page.kind, PageKind::Asleep | PageKind::Frozen { .. })
                && !shown.contains(&tab);
            let mut stays_asleep = asleep;
            if asleep && !applied.asleep {
                if listed.page.kind == PageKind::Asleep {
                    stays_asleep = self.sleep_when_asked(listed, engine_tab, engine);
                } else if engine.discard(engine_tab).unwrap_or(false) {
                    self.suspend_media_for_discard(&tab);
                }
            }
            next.asleep = stays_asleep;
            if next != applied {
                self.bridge.lock().applied.insert(tab, next);
            }
        }
    }
}

impl AppCoordinator {
    pub(crate) fn forget_closed_window(&self, window: &WindowId) {
        self.end_capture_in(window);
        crate::little_handoff::closed(window);
        self.close_popup(window);
        self.shut_side_panel(window);
        let mut bridge = self.bridge.lock();
        bridge.toolbar_snapshots.remove(window);
        bridge.snapshots_pending.remove(window);
        bridge.pin_dialogs.remove(window);
    }
}

impl crate::coordinator::Bridge {
    pub(crate) fn profile_generation(&self, profile: &ProfileId) -> u64 {
        self.profile_generations.get(profile).copied().unwrap_or(0)
    }

    pub(crate) fn bump_profile_generation(&mut self, profile: &ProfileId) -> u64 {
        let next = self.profile_generation(profile).wrapping_add(1);
        self.profile_generations.insert(profile.clone(), next);
        next
    }

    pub(crate) fn forget_closed_tabs(&mut self, open: impl Fn(&TabId) -> bool) {
        self.media_access.retain(|tab, _| open(tab));
        self.scrolled_down.retain(|tab| open(tab));
        self.back_to_new_tab.retain(|tab| open(tab));
        self.new_tab_shown.retain(|tab, _| open(tab));
        self.engine_new_tabs.retain(|tab| open(tab));
        self.replace_notes.retain(|tab, _| open(tab));
        self.action_states.retain(|tab, _| open(tab));
        self.hard_reload_on_bind.retain(|tab| open(tab));
        self.site.keep_tabs(&open);
        self.typed_redirects.keep_tabs(&open);
        self.tab_pictures.retain_open(&open);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProfileStatus {
    Live,
    Gone,
    Indeterminate,
}

pub(crate) fn profile_info_status(
    result: &ardia_engine::EngineResult<ardia_engine::ProfileInfo>,
) -> ProfileStatus {
    match result {
        Ok(info) if !info.destroyed => ProfileStatus::Live,
        Ok(_) => ProfileStatus::Gone,
        Err(problem) if problem.is_gone() => ProfileStatus::Gone,
        Err(_) => ProfileStatus::Indeterminate,
    }
}

pub(crate) fn engine_profile_status(
    engine: &dyn BrowserEngine,
    id: EngineProfileId,
) -> ProfileStatus {
    profile_info_status(&engine.profile_info(id))
}

pub(crate) fn engine_profile_gone(engine: &dyn BrowserEngine, id: EngineProfileId) -> bool {
    engine_profile_status(engine, id) == ProfileStatus::Gone
}

pub(crate) fn canonical_profile_folder(state: &BrowserState, profile: &ProfileId) -> String {
    chromium_profile_folder(&state.engine_profile(profile))
}

fn changed_profile(
    state: &BrowserState,
    profiles: &crate::maps::ProfileMap,
    profile_keys: &std::collections::HashMap<ProfileId, String>,
    tab: &TabId,
    bound: Option<EngineProfileId>,
) -> bool {
    bound.is_some_and(|bound| {
        state.tab(tab.as_str()).is_some_and(|listed| {
            if let Some(target) = profiles.engine_of(&listed.profile_id) {
                target != bound
            } else {
                let wanted = canonical_profile_folder(state, &listed.profile_id);
                !profile_keys.iter().any(|(other, key)| {
                    !other.is_incognito()
                        && chromium_profile_folder(key) == wanted
                        && profiles.engine_of(other) == Some(bound)
                })
            }
        })
    })
}

pub fn chromium_profile_folder(engine_profile: &str) -> String {
    if engine_profile.is_empty() {
        "Default".to_owned()
    } else if engine_profile == "Default" || engine_profile.starts_with("Profile ") {
        engine_profile.to_owned()
    } else {
        format!("Profile {engine_profile}")
    }
}

#[cfg(test)]
mod little_frame_tests {
    use super::*;

    #[test]
    fn little_ardia_engine_windows_open_at_the_saved_size() {
        let frame = little_ardia_frame([900.0, 640.0]);
        assert_eq!((frame.width, frame.height), (900.0, 640.0));
        let broken = little_ardia_frame([f64::NAN, -4.0]);
        assert_eq!((broken.width, broken.height), (900.0, 640.0));
    }

    fn coordinator_with_mock() -> (Arc<AppCoordinator>, Arc<ardia_engine::MockBrowserEngine>) {
        coordinator_with_backend(EngineBackend::Mock)
    }

    fn coordinator_with_backend(
        backend: EngineBackend,
    ) -> (Arc<AppCoordinator>, Arc<ardia_engine::MockBrowserEngine>) {
        let store = Arc::new(ardia_state::BrowserStore::in_memory(
            BrowserState::from_session(
                ardia_state::persistence::session::SessionData::fresh(Default::default()),
                1_795_000_000_000,
            ),
            ardia_state::ids::IdGen::with_launch("reconcile"),
        ));
        let engine = Arc::new(ardia_engine::MockBrowserEngine::started().reporting(backend));
        let app = AppCoordinator::new(
            store,
            engine.clone(),
            crate::coordinator::CoordinatorConfig {
                scratch: true,
                ..Default::default()
            },
        );
        app.set_waker(|| {});
        app.start();
        for _ in 0..12 {
            if app.pump().rounds == 0 {
                break;
            }
        }
        (app, engine)
    }

    #[test]
    fn an_existing_chromium_tab_refreshes_its_loading_color_after_appearance_changes() {
        use ardia_engine::mock::MockCall;
        use ardia_state::settings::SettingsPatch;

        let (app, engine) = coordinator_with_backend(EngineBackend::Mac);
        let window = app.store().snapshot().window_order[0].clone();
        let set_appearance = |appearance| {
            app.dispatch_action(Action::UpdateSettings {
                patch: SettingsPatch::new().set("appearance", appearance),
                from_sync: false,
            })
            .unwrap();
            app.pump();
        };
        set_appearance("light");
        let tab = app
            .dispatch_action(Action::NewTab {
                window,
                tab: ardia_state::actions::NewTab {
                    url: Some("https://page.example/".into()),
                    ..Default::default()
                },
            })
            .unwrap()
            .tab
            .unwrap();
        app.pump();
        let bound = app
            .engine_tab(&tab)
            .expect("tab is bound before the switch");
        let colors = || {
            engine
                .calls()
                .into_iter()
                .filter_map(|call| match call {
                    MockCall::Tab(id, TabCommand::SetContentsBackgroundColor { color })
                        if id == bound =>
                    {
                        color
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let light = colors();
        assert_eq!(light.len(), 1);
        set_appearance("dark");
        let dark = colors();
        assert_eq!(dark.len(), 2);
        assert_eq!(app.engine_tab(&tab), Some(bound));
        assert!(dark[1].r < light[0].r);
        app.reconcile();
        assert_eq!(colors(), dark);
    }

    struct SwitchWorld {
        app: Arc<AppCoordinator>,
        engine: Arc<ardia_engine::MockBrowserEngine>,
        window: WindowId,
        engine_window: EngineWindowId,
        tabs: [(TabId, EngineTabId); 3],
    }

    impl SwitchWorld {
        fn new() -> SwitchWorld {
            let (app, engine) = coordinator_with_mock();
            let window = app.store().snapshot().window_order[0].clone();
            let first = app
                .store()
                .snapshot()
                .window(window.as_str())
                .and_then(|browser| browser.active_tab())
                .cloned()
                .expect("the window starts with a tab");
            let mut opened = vec![first];
            for url in ["https://second.example/", "https://third.example/"] {
                let tab = app
                    .dispatch_action(Action::NewTab {
                        window: window.clone(),
                        tab: ardia_state::actions::NewTab {
                            url: Some(url.into()),
                            ..Default::default()
                        },
                    })
                    .unwrap()
                    .tab
                    .unwrap();
                app.pump();
                opened.push(tab);
            }
            let engine_window = app.engine_window(&window).expect("bound window");
            let bound = |tab: &TabId| (tab.clone(), app.engine_tab(tab).expect("bound tab"));
            let tabs = [bound(&opened[0]), bound(&opened[1]), bound(&opened[2])];
            SwitchWorld {
                app,
                engine,
                window,
                engine_window,
                tabs,
            }
        }

        fn select(&self, which: usize) {
            self.app
                .store()
                .dispatch(Action::ActivateTab {
                    tab: self.tabs[which].0.clone(),
                })
                .unwrap();
        }

        fn defer(&self, which: usize) -> Option<u64> {
            let (tab, engine_tab) = &self.tabs[which];
            self.app
                .defer_tab_switch(&self.window, self.engine_window, *engine_tab, tab)
        }

        fn ticket(&self, which: usize) -> u64 {
            self.app
                .tab_switch_ticket_for(&self.window, &self.tabs[which].0)
        }

        fn release(&self, which: usize, ticket: u64) {
            self.app
                .release_tab_switch(&self.window, &self.tabs[which].0, ticket);
        }

        fn activations(&self, which: usize) -> usize {
            let shown = self.tabs[which].1;
            self.engine
                .calls()
                .into_iter()
                .filter(|call| {
                    matches!(
                        call,
                        ardia_engine::mock::MockCall::Window(id, ardia_engine::WindowCommand::ActivateTab { tab })
                            if *id == self.engine_window && *tab == shown
                    )
                })
                .count()
        }

        fn shown(&self) -> Option<EngineTabId> {
            let bridge = self.app.bridge.lock();
            bridge.engine_active.get(&self.window).copied()
        }

        fn deferred(&self) -> Option<(TabId, u64)> {
            let bridge = self.app.bridge.lock();
            bridge
                .deferred_activate
                .get(&self.window)
                .map(|(_, _, tab, generation)| (tab.clone(), *generation))
        }

        fn open_ticket(&self) -> Option<crate::coordinator::TabSwitchTicket> {
            let bridge = self.app.bridge.lock();
            bridge.tab_switches.get(&self.window).cloned()
        }

        fn echoes(&self) -> usize {
            let bridge = self.app.bridge.lock();
            bridge.strip_follow.pending_echoes(&self.window)
        }
    }

    #[test]
    fn a_newer_switch_released_before_reconcile_is_not_lost_to_an_older_deferral() {
        let world = SwitchWorld::new();
        assert_eq!(world.shown(), Some(world.tabs[2].1));
        world.select(1);
        let older = world
            .defer(1)
            .expect("the switch to the second tab is deferred");
        world.select(0);
        let newer = world.ticket(0);
        assert_ne!(newer, 0);
        assert_ne!(newer, older);
        let before = world.activations(1);
        world.release(0, newer);
        assert_eq!(
            world.activations(1),
            before,
            "the older deferral isn't flushed"
        );
        assert_eq!(
            world.open_ticket().map(|open| (open.tab, open.released)),
            Some((world.tabs[0].0.clone(), true))
        );
        assert_eq!(
            world.defer(0),
            None,
            "a switch released before reconcile reaches it is never deferred"
        );
        world.app.reconcile();
        assert_eq!(world.shown(), Some(world.tabs[0].1));
        assert_eq!(world.deferred(), None);
        assert_eq!(world.open_ticket(), None);
    }

    #[test]
    fn a_stale_release_from_an_earlier_switch_to_the_same_tab_leaves_the_newer_one_deferred() {
        let world = SwitchWorld::new();
        world.select(1);
        let first_visit = world.ticket(1);
        world.select(0);
        let between = world.ticket(0);
        world.select(1);
        let second_visit = world.defer(1).expect("deferred");
        assert!(first_visit != second_visit && between != second_visit);
        let before = world.activations(1);
        world.release(1, first_visit);
        assert_eq!(
            world.activations(1),
            before,
            "a stale release flushes nothing"
        );
        assert_eq!(
            world.deferred(),
            Some((world.tabs[1].0.clone(), second_visit))
        );
        world.release(1, second_visit);
        assert_eq!(world.activations(1), before + 1);
        assert_eq!(world.deferred(), None);
        assert_eq!(
            world.open_ticket(),
            None,
            "the shown switch spends its ticket"
        );
        assert_eq!(world.shown(), Some(world.tabs[1].1));
    }

    #[test]
    fn a_release_after_its_window_closed_is_ignored() {
        let world = SwitchWorld::new();
        world.select(1);
        let ticket = world.defer(1).expect("deferred");
        world.engine.emit(EngineEvent::WindowClosed {
            window: world.engine_window,
        });
        world.app.pump();
        assert_eq!(world.open_ticket(), None);
        assert_eq!(world.deferred(), None);
        let before = world.activations(1);
        world.release(1, ticket);
        assert_eq!(world.activations(1), before);
        assert_eq!(
            world.open_ticket(),
            None,
            "a late release recreates nothing"
        );
        assert_eq!(world.ticket(1), 0, "a closed window hands out no tickets");
    }

    #[test]
    fn a_later_visit_to_a_tab_is_not_left_to_the_timer_of_an_abandoned_deferral() {
        let world = SwitchWorld::new();
        WAKES_SWITCHES_WITHOUT_A_WINDOW.with(|wakes| wakes.set(true));
        assert_eq!(world.shown(), Some(world.tabs[2].1));

        world.select(1);
        world.app.reconcile();
        let (deferred_tab, first_visit) = world
            .deferred()
            .expect("reconcile defers the switch to the second tab");
        assert_eq!(deferred_tab, world.tabs[1].0);

        let restoring = world
            .app
            .store()
            .dispatch(Action::NewTab {
                window: world.window.clone(),
                tab: ardia_state::actions::NewTab {
                    url: Some("https://restoring.example/".into()),
                    ..Default::default()
                },
            })
            .unwrap()
            .tab
            .unwrap();
        world
            .app
            .bridge
            .lock()
            .pending_restores
            .insert(restoring.clone(), 1);
        world
            .app
            .store()
            .dispatch(Action::ActivateTab {
                tab: restoring.clone(),
            })
            .unwrap();
        world.app.reconcile();
        assert_eq!(world.app.engine_tab(&restoring), None);
        assert_eq!(
            world.deferred(),
            None,
            "switching to a tab with no live page drops the abandoned deferral"
        );
        assert_eq!(
            world.open_ticket(),
            None,
            "the abandoned switch's ticket is retired with its deferral"
        );

        world.select(1);
        let second_visit = world.ticket(1);
        assert_ne!(second_visit, first_visit);
        world.app.reconcile();
        assert_eq!(
            world.deferred(),
            Some((world.tabs[1].0.clone(), second_visit)),
            "the second visit is deferred under its own ticket"
        );

        let before = world.activations(1);
        world
            .app
            .flush_deferred_activate(&world.window, Some(first_visit));
        assert_eq!(
            world.activations(1),
            before,
            "the first visit's timer can't show the second visit"
        );
        world.release(1, second_visit);
        assert_eq!(world.activations(1), before + 1);
        assert_eq!(world.shown(), Some(world.tabs[1].1));
    }

    #[test]
    fn a_new_ticket_for_the_deferred_tab_replaces_its_deferral_and_silences_the_old_timer() {
        let world = SwitchWorld::new();
        WAKES_SWITCHES_WITHOUT_A_WINDOW.with(|wakes| wakes.set(true));
        world.select(1);
        world.app.reconcile();
        let (_, first_visit) = world.deferred().expect("deferred");

        world.select(0);
        assert_ne!(world.ticket(0), 0);
        world.select(1);
        let second_visit = world.ticket(1);
        assert_ne!(second_visit, first_visit);
        world.app.reconcile();
        assert_eq!(
            world.deferred(),
            Some((world.tabs[1].0.clone(), second_visit)),
            "reconcile replaces a deferral whose ticket is no longer open"
        );

        let before = world.activations(1);
        world
            .app
            .flush_deferred_activate(&world.window, Some(first_visit));
        assert_eq!(world.activations(1), before, "the old timer is silent");
        world
            .app
            .flush_deferred_activate(&world.window, Some(second_visit));
        assert_eq!(
            world.activations(1),
            before + 1,
            "the current switch's own timer is still its backstop"
        );
    }

    #[test]
    fn a_deferred_switch_expects_its_chromium_echo_only_once_it_is_sent() {
        let world = SwitchWorld::new();
        let quiet = world.echoes();
        world.select(1);
        let ticket = world.defer(1).expect("deferred");
        assert_eq!(
            world.echoes(),
            quiet,
            "deferring sends nothing, so it expects no echo"
        );
        world.select(2);
        world.app.reconcile();
        assert_eq!(world.deferred(), None);
        assert_eq!(
            world.echoes(),
            quiet,
            "a cancelled deferral leaves no expected echo"
        );
        world.select(1);
        let ticket = world
            .defer(1)
            .filter(|next| *next != ticket)
            .expect("deferred again");
        world.release(1, ticket);
        assert_eq!(
            world.echoes(),
            quiet + 1,
            "the release sends one activation and expects one echo"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn menu_shared_profile_binding_starts_loading_extensions() {
        let (app, engine) = coordinator_with_mock();
        let default = app.store().snapshot().profile_order[0].clone();
        let engine_profile = app.engine_profile(&default).expect("loaded default");
        let work = app
            .dispatch_action(Action::CreateProfile {
                name: "Work".into(),
                color: None,
                icon: None,
            })
            .unwrap()
            .profile
            .unwrap();
        app.dispatch_action(Action::ShareProfileData {
            profile: work.clone(),
            with: default,
        })
        .unwrap();
        assert_eq!(app.engine_profile(&work), None);
        let calls_before = engine.calls().len();
        assert_eq!(app.resolve_profile(&work), Some(engine_profile));
        assert!(engine.calls()[calls_before..].iter().any(|call| matches!(
            call,
            ardia_engine::mock::MockCall::Service { name, .. } if name == "ac_extensions_list"
        )));
    }

    #[test]
    fn shared_profile_shortcut_resumes_waiting_download_settings() {
        let (app, engine) = coordinator_with_mock();
        let default = app.store().snapshot().profile_order[0].clone();
        let work = app
            .dispatch_action(Action::CreateProfile {
                name: "Work".into(),
                color: None,
                icon: None,
            })
            .unwrap()
            .profile
            .unwrap();
        app.dispatch_action(Action::ShareProfileData {
            profile: work.clone(),
            with: default,
        })
        .unwrap();
        assert_eq!(app.engine_profile(&work), None);
        let calls_before = engine.calls().len();
        let _ = app.cached_download_settings(&work);
        for _ in 0..12 {
            if app.pump().rounds == 0 {
                break;
            }
        }
        assert!(app.engine_profile(&work).is_some());
        assert!(
            engine.calls()[calls_before..].iter().any(|call| matches!(
                call,
                ardia_engine::mock::MockCall::Service { name, .. } if name == "ac_downloads_settings"
            )),
            "shared-profile shortcut must resume waiting download settings via note_profile_loaded"
        );
    }

    #[test]
    fn stale_private_profile_reply_is_discarded_after_original_shares_data() {
        let (app, _) = coordinator_with_mock();
        let window = app.store().snapshot().window_order[0].clone();
        let default = app.store().snapshot().profile_order[0].clone();
        let work = app
            .dispatch_action(Action::CreateProfile {
                name: "Work".into(),
                color: None,
                icon: None,
            })
            .unwrap()
            .profile
            .unwrap();
        app.dispatch_action(Action::SwitchProfile {
            window: window.clone(),
            profile: work.clone(),
        })
        .unwrap();
        for _ in 0..12 {
            if app.pump().rounds == 0 {
                break;
            }
        }
        let old_work_engine = app.engine_profile(&work).expect("work loaded");
        let old_folder = app.store().snapshot().engine_profile(&work);
        let private_work = ProfileId::incognito(&window, &work);
        let stale_wait_id = {
            let mut bridge = app.bridge.lock();
            bridge.next_profile_wait += 1;
            let id = bridge.next_profile_wait;
            bridge.extension_watched.insert(private_work.clone());
            bridge.profile_waits.insert(private_work.clone(), id);
            id
        };

        app.dispatch_action(Action::ShareProfileData {
            profile: work.clone(),
            with: default,
        })
        .unwrap();
        for _ in 0..12 {
            if app.pump().rounds == 0 {
                break;
            }
        }

        assert!(!app.bridge.lock().extension_watched.contains(&private_work));

        let newer_wait_id = {
            let mut bridge = app.bridge.lock();
            bridge.next_profile_wait += 1;
            let id = bridge.next_profile_wait;
            bridge.profile_waits.insert(private_work.clone(), id);
            id
        };

        let stale_private_engine = EngineProfileId::from_raw(999).unwrap();
        app.profile_ready(
            &private_work,
            stale_wait_id,
            ExpectedProfile::Private {
                original: work,
                original_engine: old_work_engine,
                expected_folder: old_folder,
            },
            Ok(stale_private_engine),
        );
        assert_eq!(
            app.engine_profile(&private_work),
            None,
            "late private completion from pre-share storage must be discarded"
        );
        assert_eq!(
            app.bridge.lock().profile_waits.get(&private_work),
            Some(&newer_wait_id),
            "a superseded private reply must not clear a newer pending private load"
        );
    }

    #[test]
    fn sharing_a_profile_clears_stale_cached_download_settings() {
        let (app, engine) = coordinator_with_mock();
        engine.set_service_handler("ac_downloads_settings", |profile_dir, _| {
            let folder = if profile_dir.ends_with("Default") {
                "/tmp/personal-downloads"
            } else {
                "/tmp/work-downloads"
            };
            Ok(json!({
                "folder": folder,
                "askWhereToSave": false,
                "managed": false
            }))
        });
        let window = app.store().snapshot().window_order[0].clone();
        let default = app.store().snapshot().profile_order[0].clone();
        let work = app
            .dispatch_action(Action::CreateProfile {
                name: "Work".into(),
                color: None,
                icon: None,
            })
            .unwrap()
            .profile
            .unwrap();
        app.dispatch_action(Action::SwitchProfile {
            window,
            profile: work.clone(),
        })
        .unwrap();
        for _ in 0..12 {
            if app.pump().rounds == 0 {
                break;
            }
        }
        let _ = app.cached_download_settings(&work);
        for _ in 0..12 {
            if app.pump().rounds == 0 {
                break;
            }
        }
        assert_eq!(
            app.cached_download_settings(&work)
                .map(|settings| settings.folder),
            Some("/tmp/work-downloads".to_owned())
        );

        app.dispatch_action(Action::ShareProfileData {
            profile: work.clone(),
            with: default,
        })
        .unwrap();
        for _ in 0..12 {
            if app.pump().rounds == 0 {
                break;
            }
        }
        assert_eq!(
            app.cached_download_settings(&work),
            None,
            "sharing a profile clears stale cached download settings and triggers a fresh read"
        );
        for _ in 0..12 {
            if app.pump().rounds == 0 {
                break;
            }
        }
        assert_eq!(
            app.cached_download_settings(&work)
                .map(|settings| settings.folder),
            Some("/tmp/personal-downloads".to_owned()),
            "after sharing, download settings reflect the shared profile's folder"
        );
    }

    #[test]
    fn binding_a_pre_share_engine_tab_records_the_engines_actual_profile_and_retires_it() {
        let (app, engine) = coordinator_with_mock();
        let window = app.store().snapshot().window_order[0].clone();
        let engine_window = app.engine_window(&window).expect("engine window");
        let default = app.store().snapshot().profile_order[0].clone();
        let default_engine = app.engine_profile(&default).expect("default loaded");
        let work = app
            .dispatch_action(Action::CreateProfile {
                name: "Work".into(),
                color: None,
                icon: None,
            })
            .unwrap()
            .profile
            .unwrap();
        let work_sibling = app
            .dispatch_action(Action::CreateProfile {
                name: "Work Sibling".into(),
                color: None,
                icon: None,
            })
            .unwrap()
            .profile
            .unwrap();
        app.dispatch_action(Action::ShareProfileData {
            profile: work_sibling,
            with: work.clone(),
        })
        .unwrap();
        app.dispatch_action(Action::SwitchProfile {
            window: window.clone(),
            profile: work.clone(),
        })
        .unwrap();
        for _ in 0..12 {
            if app.pump().rounds == 0 {
                break;
            }
        }
        let old_work_engine = app.engine_profile(&work).expect("work loaded");
        assert_ne!(old_work_engine, default_engine);

        app.dispatch_action(Action::ShareProfileData {
            profile: work.clone(),
            with: default,
        })
        .unwrap();
        for _ in 0..12 {
            if app.pump().rounds == 0 {
                break;
            }
        }
        assert_eq!(app.engine_profile(&work), Some(default_engine));

        let pre_share_engine_tab = engine
            .open_tab(
                engine_window,
                OpenTab {
                    url: "https://pending-link.example/".into(),
                    profile: old_work_engine,
                    foreground: false,
                },
            )
            .expect("pre-share engine tab");
        assert_eq!(
            engine.tab_info(pre_share_engine_tab).unwrap().profile,
            Some(old_work_engine)
        );

        let link_tab = app
            .dispatch_action(Action::NewTab {
                window: window.clone(),
                tab: ardia_state::actions::NewTab {
                    url: Some("https://pending-link.example/".into()),
                    profile: Some(work),
                    ..Default::default()
                },
            })
            .unwrap()
            .tab
            .expect("link tab");
        app.bind_tab(&link_tab, pre_share_engine_tab, &window);
        assert_eq!(
            app.bridge.lock().tab_profiles.get(&link_tab).copied(),
            Some(old_work_engine),
            "bind_tab must record the engine tab's actual profile rather than the refreshed cache"
        );
        for _ in 0..12 {
            if app.pump().rounds == 0 {
                break;
            }
        }
        let replacement = app
            .engine_tab(&link_tab)
            .expect("link tab reopened in shared profile");
        assert_ne!(
            replacement, pre_share_engine_tab,
            "changed_profile retires a pre-share link tab once bind_tab records its real engine profile"
        );
        assert_eq!(
            engine.tab_info(replacement).unwrap().profile,
            Some(default_engine)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab_lifecycle::tests::World;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn page_slot_restores_the_same_frame_after_an_unacknowledged_hide() {
        let mut placement = SlotPlacement::default();
        let now = Instant::now();
        let frame = Rect::new(240.0, 45.0, 700.0, 560.0);
        assert_eq!(
            placement.try_update(Some(frame.into()), now, |_| Ok(())),
            Some(Ok(()))
        );

        let error = EngineError::failed("hide applied without acknowledgment");
        assert_eq!(
            placement.try_update(None, now, |_| Err(error.clone())),
            Some(Err(error))
        );
        assert!(!placement.is_visible());
        assert_eq!(
            placement.try_update(Some(frame.into()), now, |requested| {
                assert_eq!(requested, Some(frame));
                Ok(())
            }),
            Some(Ok(()))
        );
        assert!(placement.is_visible());
    }

    #[test]
    fn page_slot_retries_without_a_new_frame_and_stops_after_the_budget() {
        let mut placement = SlotPlacement::default();
        let mut now = Instant::now();
        let frame = Rect::new(240.0, 45.0, 700.0, 560.0);
        let error = EngineError::failed("show applied without acknowledgment");
        for _ in 0..PAGE_SLOT_ATTEMPTS {
            assert_eq!(
                placement.try_update(Some(frame.into()), now, |_| Err(error.clone())),
                Some(Err(error.clone()))
            );
            assert_eq!(
                placement.try_update(Some(frame.into()), now, |_| unreachable!()),
                None
            );
            now += PAGE_SLOT_RETRY_DELAY;
        }
        assert!(!placement.needs_retry());
        assert_eq!(
            placement.try_update(Some(frame.into()), now, |_| unreachable!()),
            None
        );
        assert_eq!(
            placement.try_update(None, now, |requested| {
                assert_eq!(requested, None);
                Ok(())
            }),
            Some(Ok(()))
        );
        assert_eq!(placement, SlotPlacement::Hidden);
    }

    #[test]
    fn page_slot_retries_an_unacknowledged_hide_without_a_layout_change() {
        let frame = Rect::new(240.0, 45.0, 700.0, 560.0);
        let mut placement = SlotPlacement::Placed(frame.into());
        let now = Instant::now();
        let error = EngineError::failed("temporary hide failure");
        assert_eq!(
            placement.try_update(None, now, |_| Err(error.clone())),
            Some(Err(error))
        );
        assert!(placement.needs_retry());
        assert_eq!(
            placement.try_update(None, now + PAGE_SLOT_RETRY_DELAY, |_| Ok(())),
            Some(Ok(()))
        );
        assert_eq!(placement, SlotPlacement::Hidden);
    }

    #[test]
    fn page_slot_does_not_spend_retry_budget_while_tab_is_still_opening() {
        let mut placement = SlotPlacement::default();
        let mut now = Instant::now();
        let frame = Rect::new(240.0, 45.0, 700.0, 560.0);
        let opening = EngineError::failed("that tab is still opening");
        for _ in 0..(PAGE_SLOT_ATTEMPTS + 2) {
            assert_eq!(
                placement.try_update(Some(frame.into()), now, |_| Err(opening.clone())),
                Some(Err(opening.clone()))
            );
            assert!(!placement.needs_retry());
            assert_eq!(placement, SlotPlacement::Hidden);
        }
        let error = EngineError::failed("temporary placement failure");
        for _ in 0..(PAGE_SLOT_ATTEMPTS - 1) {
            assert_eq!(
                placement.try_update(Some(frame.into()), now, |_| Err(error.clone())),
                Some(Err(error.clone()))
            );
            assert!(placement.needs_retry());
            now += PAGE_SLOT_RETRY_DELAY;
        }
        assert_eq!(
            placement.try_update(Some(frame.into()), now, |requested| {
                assert_eq!(requested, Some(frame));
                Ok(())
            }),
            Some(Ok(()))
        );
        assert_eq!(placement, SlotPlacement::Placed(frame.into()));
    }

    struct SlotTransport {
        backend: EngineBackend,
        calls: parking_lot::Mutex<Vec<(String, Value)>>,
        fail_shows: parking_lot::Mutex<std::collections::VecDeque<String>>,
        next_tab: std::sync::atomic::AtomicUsize,
    }

    impl ardia_engine::desktop::DesktopTransport for SlotTransport {
        fn backend(&self) -> EngineBackend {
            self.backend
        }
        fn has_host_calls(&self) -> bool {
            true
        }
        fn host_call(
            &self,
            verb: &str,
            args: &Value,
            _window: u64,
            done: ardia_engine::desktop::Done,
        ) {
            self.calls.lock().push((verb.to_owned(), args.clone()));
            let reply = match verb {
                "tab.create" => json!({
                    "tab": self.next_tab.fetch_add(1, Ordering::Relaxed) + 1
                }),
                "tab.show" => match self.fail_shows.lock().pop_front() {
                    Some(error) => json!({ "error": error }),
                    None => json!({ "ok": true }),
                },
                _ => json!({ "ok": true }),
            };
            done(Ok(reply));
        }
        fn engine_call(
            &self,
            _name: &ardia_engine::services::ServiceName,
            _profile: &str,
            _args: ardia_engine::services::ServiceArgs,
        ) -> Reply<Value> {
            Reply::ready(Ok(json!({})))
        }
        fn engine_call_secret(
            &self,
            _name: &ardia_engine::services::ServiceName,
            _profile: &str,
            _args: ardia_engine::services::ServiceArgs,
        ) -> Reply<ardia_engine::services::SecretValue> {
            Reply::ready(Ok(ardia_engine::services::SecretValue::new(json!({}))))
        }
        fn install_sink(
            &self,
            _sink: ardia_engine::desktop::Sink,
        ) -> ardia_engine::EngineResult<()> {
            Ok(())
        }
        fn abandon_host_calls(&self) {}
        fn cancel_service_calls(&self) {}
    }

    struct SharedTransport(Arc<SlotTransport>);

    impl ardia_engine::desktop::DesktopTransport for SharedTransport {
        fn backend(&self) -> EngineBackend {
            self.0.backend()
        }
        fn has_host_calls(&self) -> bool {
            self.0.has_host_calls()
        }
        fn host_call(
            &self,
            verb: &str,
            args: &Value,
            window: u64,
            done: ardia_engine::desktop::Done,
        ) {
            self.0.host_call(verb, args, window, done);
        }
        fn engine_call(
            &self,
            name: &ardia_engine::services::ServiceName,
            profile: &str,
            args: ardia_engine::services::ServiceArgs,
        ) -> Reply<Value> {
            self.0.engine_call(name, profile, args)
        }
        fn engine_call_secret(
            &self,
            name: &ardia_engine::services::ServiceName,
            profile: &str,
            args: ardia_engine::services::ServiceArgs,
        ) -> Reply<ardia_engine::services::SecretValue> {
            self.0.engine_call_secret(name, profile, args)
        }
        fn install_sink(
            &self,
            sink: ardia_engine::desktop::Sink,
        ) -> ardia_engine::EngineResult<()> {
            self.0.install_sink(sink)
        }
        fn abandon_host_calls(&self) {
            self.0.abandon_host_calls();
        }
        fn cancel_service_calls(&self) {
            self.0.cancel_service_calls();
        }
    }

    struct SlotApp {
        app: Arc<AppCoordinator>,
        transport: Arc<SlotTransport>,
        window: WindowId,
        tab: TabId,
        frame: Rect,
    }

    impl SlotApp {
        fn new(backend: EngineBackend) -> Self {
            use ardia_engine::NativeWindowHandle;
            use ardia_engine::desktop::DesktopEngine;
            let transport = Arc::new(SlotTransport {
                backend,
                calls: parking_lot::Mutex::new(Vec::new()),
                fail_shows: parking_lot::Mutex::new(std::collections::VecDeque::new()),
                next_tab: std::sync::atomic::AtomicUsize::new(0),
            });
            #[allow(clippy::arc_with_non_send_sync)]
            let engine: Arc<dyn BrowserEngine> =
                Arc::new(DesktopEngine::new(SharedTransport(transport.clone())).unwrap());
            engine.run_with_args(&[]).unwrap();
            let store = Arc::new(ardia_state::BrowserStore::in_memory(
                BrowserState::from_session(
                    ardia_state::persistence::session::SessionData::fresh(Default::default()),
                    1_795_000_000_000,
                ),
                ardia_state::ids::IdGen::with_launch("slot-reconcile"),
            ));
            let app = AppCoordinator::new(
                store,
                engine,
                crate::coordinator::CoordinatorConfig {
                    scratch: true,
                    ..Default::default()
                },
            );
            app.set_waker(|| {});
            app.start();
            let window = app.store().snapshot().window_order[0].clone();
            let frame = Rect::new(240.0, 45.0, 700.0, 560.0);
            app.attach_app_window(
                &window,
                NativeWindowHandle(std::ptr::dangling_mut::<std::ffi::c_void>()),
                frame,
            );
            let tab = app
                .dispatch_action(Action::NewTab {
                    window: window.clone(),
                    tab: ardia_state::actions::NewTab {
                        url: Some("https://slot-reconcile.test/".into()),
                        ..Default::default()
                    },
                })
                .unwrap()
                .tab
                .unwrap();
            Self {
                app,
                transport,
                window,
                tab,
                frame,
            }
        }

        fn pump_all(&self) {
            for _ in 0..8 {
                if self.app.pump().rounds == 0 {
                    break;
                }
            }
        }

        fn show_calls(&self) -> Vec<Value> {
            self.transport
                .calls
                .lock()
                .iter()
                .filter(|(verb, _)| verb == "tab.show")
                .map(|(_, args)| args.clone())
                .collect()
        }

        fn slots(&self, holes: Vec<ardia_engine::PageHole>) {
            use ardia_ui::UiHost;
            self.app.page_slots(
                self.window.clone(),
                vec![(self.tab.clone(), self.frame)],
                holes
                    .into_iter()
                    .map(|hole| (self.tab.clone(), hole))
                    .collect(),
            );
            self.pump_all();
        }

        fn retried(&self, shows: usize) {
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline && self.show_calls().len() < shows {
                std::thread::sleep(Duration::from_millis(10));
                self.pump_all();
            }
        }
    }

    #[test]
    fn windows_page_slots_cut_holes_and_retry_a_failed_hole_update() {
        let h = SlotApp::new(EngineBackend::Windows);
        let menu = ardia_engine::PageHole::new(Rect::new(300.0, 200.0, 240.0, 320.0), 12.0);
        let moved = ardia_engine::PageHole::new(Rect::new(320.0, 220.0, 240.0, 320.0), 12.0);
        h.slots(Vec::new());
        assert_eq!(h.show_calls().len(), 1);
        h.slots(vec![menu]);
        let shows = h.show_calls();
        assert_eq!(shows.len(), 2, "a menu over the page re-places it");
        assert_eq!(
            shows[1]["holes"],
            json!([[300.0, 200.0, 240.0, 320.0, 12.0]])
        );
        assert_eq!(shows[1]["width"], json!(700.0));
        h.slots(vec![menu]);
        assert_eq!(h.show_calls().len(), 2, "an unchanged hole sends nothing");

        h.transport
            .fail_shows
            .lock()
            .push_back("hole update failed".into());
        h.slots(vec![moved]);
        assert_eq!(h.show_calls().len(), 3);
        assert!(
            h.app
                .bridge
                .lock()
                .page_slot_retries
                .contains_key(&h.window)
        );
        h.retried(4);
        let shows = h.show_calls();
        assert_eq!(shows.len(), 4, "a failed hole update is retried");
        assert_eq!(
            shows[3]["holes"],
            json!([[320.0, 220.0, 240.0, 320.0, 12.0]])
        );
        assert!(
            !h.app
                .bridge
                .lock()
                .page_slot_retries
                .contains_key(&h.window)
        );

        h.transport
            .fail_shows
            .lock()
            .push_back("applied without acknowledgment".into());
        h.slots(vec![menu]);
        assert_eq!(h.show_calls().len(), 5);
        h.slots(Vec::new());
        let shows = h.show_calls();
        assert_eq!(
            shows.len(),
            6,
            "closing the menu restores the page even when its hole was never acknowledged"
        );
        assert!(shows[5].get("holes").is_none());
        assert_eq!(shows[5]["visible"], json!(true));
    }

    #[test]
    fn a_reserved_shortcut_pressed_in_a_linux_page_runs_ardias_command_in_that_window() {
        use ardia_engine::{KeyEvent, KeyEventKind, Modifiers};
        let press = |key_code: u16, characters: &str, modifiers: Modifiers| KeyEvent {
            kind: KeyEventKind::Down,
            key_code,
            characters: String::new(),
            characters_ignoring_modifiers: characters.to_owned(),
            modifiers,
            is_repeat: false,
        };
        let ctrl = Modifiers::CONTROL;
        let h = SlotApp::new(EngineBackend::Linux);
        let engine_window = h.app.engine_window(&h.window).expect("attached");
        h.app.take_effects();
        for (event, id) in [
            (press(0x54, "t", ctrl), "newTab"),
            (press(0x4C, "l", ctrl), "focusCommandBar"),
            (press(0xBC, ",", ctrl), "openSettings"),
            (press(0x57, "w", ctrl), "closeTab"),
            (press(0x54, "T", ctrl | Modifiers::SHIFT), "reopenClosedTab"),
            (press(0x09, "\t", ctrl), "tabSwitcher:forward"),
        ] {
            assert!(
                h.app.take_linux_page_shortcut(engine_window, &event),
                "{id} is taken from the page"
            );
            assert_eq!(
                h.app.take_effects(),
                [ShellEffect::RunCommand {
                    window: h.window.clone(),
                    window_number: None,
                    command: id.to_owned(),
                    mouse_flags: None,
                }]
            );
        }
        for event in [
            press(0x43, "c", ctrl),
            press(0x56, "v", ctrl),
            press(0x54, "t", Modifiers::NONE),
        ] {
            assert!(!h.app.take_linux_page_shortcut(engine_window, &event));
        }
        let policy = crate::policy::AppPolicy::new(Arc::downgrade(&h.app), Vec::new());
        assert!(ardia_engine::HostPolicy::pre_handle_key(
            &policy,
            engine_window,
            &press(0x4C, "l", ctrl)
        ));
        assert_eq!(h.app.take_effects().len(), 1);
        let mut released = press(0x54, "t", ctrl);
        released.kind = KeyEventKind::Up;
        assert!(!h.app.take_linux_page_shortcut(engine_window, &released));
        assert!(h.app.take_effects().is_empty());

        let windows = SlotApp::new(EngineBackend::Windows);
        let engine_window = windows
            .app
            .engine_window(&windows.window)
            .expect("attached");
        assert!(
            !windows
                .app
                .take_linux_page_shortcut(engine_window, &press(0x54, "t", ctrl)),
            "only the Linux engine asks before a page sees its keys"
        );
    }

    #[test]
    fn linux_page_slots_cut_holes_for_overlays_over_the_page() {
        let h = SlotApp::new(EngineBackend::Linux);
        let menu = ardia_engine::PageHole::new(Rect::new(300.0, 200.0, 240.0, 320.0), 12.0);
        h.slots(Vec::new());
        assert_eq!(h.show_calls().len(), 1);
        h.slots(vec![menu]);
        let shows = h.show_calls();
        assert_eq!(
            shows.len(),
            2,
            "a menu over a Linux page is cut out of the page's X window"
        );
        assert_eq!(
            shows[1]["holes"],
            json!([[300.0, 200.0, 240.0, 320.0, 12.0]])
        );
        assert!(h.app.bridge.lock().page_holes.contains_key(&h.window));
        h.slots(Vec::new());
        let shows = h.show_calls();
        assert_eq!(
            shows.len(),
            3,
            "closing the menu gives the page back its shape"
        );
        assert!(shows[2].get("holes").is_none());
        assert!(!h.app.bridge.lock().page_holes.contains_key(&h.window));
    }

    #[test]
    fn desktop_reconcile_retries_failed_placements_and_restores_after_failed_hide() {
        use ardia_ui::UiHost;
        let harness = SlotApp::new(EngineBackend::Linux);
        let (app, transport, window, tab, frame) = (
            &harness.app,
            &harness.transport,
            harness.window.clone(),
            harness.tab.clone(),
            harness.frame,
        );
        let pump_all = || harness.pump_all();
        let show_calls = || harness.show_calls();

        app.page_slots(window.clone(), vec![(tab.clone(), frame)], Vec::new());
        pump_all();
        assert_eq!(show_calls().len(), 1);
        assert_eq!(show_calls()[0]["visible"], json!(true));
        assert_eq!(show_calls()[0]["width"], json!(700.0));

        transport
            .fail_shows
            .lock()
            .push_back("hide applied without ack".into());
        app.page_slots(window.clone(), Vec::new(), Vec::new());
        pump_all();
        assert_eq!(show_calls().len(), 2);
        assert_eq!(show_calls()[1]["visible"], json!(false));
        assert!(!app.bridge.lock().engine_active.contains_key(&window));

        app.page_slots(window.clone(), vec![(tab.clone(), frame)], Vec::new());
        pump_all();
        assert_eq!(show_calls().len(), 3);
        assert_eq!(show_calls()[2]["visible"], json!(true));
        assert_eq!(show_calls()[2]["width"], json!(700.0));
        assert!(app.bridge.lock().engine_active.contains_key(&window));

        let resized = Rect::new(240.0, 45.0, 820.0, 610.0);
        transport
            .fail_shows
            .lock()
            .push_back("temporary resize failure".into());
        app.page_slots(window.clone(), vec![(tab.clone(), resized)], Vec::new());
        pump_all();
        assert_eq!(show_calls().len(), 4);
        assert_eq!(show_calls()[3]["width"], json!(820.0));
        assert!(app.bridge.lock().page_slot_retries.contains_key(&window));

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && show_calls().len() < 5 {
            std::thread::sleep(Duration::from_millis(10));
            pump_all();
        }
        assert_eq!(show_calls().len(), 5);
        assert_eq!(show_calls()[4]["width"], json!(820.0));
        assert!(!app.bridge.lock().page_slot_retries.contains_key(&window));

        let failed = Rect::new(240.0, 45.0, 900.0, 640.0);
        for _ in 0..(PAGE_SLOT_ATTEMPTS + 2) {
            transport
                .fail_shows
                .lock()
                .push_back("persistent failure".into());
        }
        app.page_slots(window.clone(), vec![(tab.clone(), failed)], Vec::new());
        pump_all();
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && app.bridge.lock().page_slot_retries.contains_key(&window)
        {
            std::thread::sleep(Duration::from_millis(10));
            pump_all();
        }
        assert!(!app.bridge.lock().page_slot_retries.contains_key(&window));
        let shown_before_quit = 5 + usize::try_from(PAGE_SLOT_ATTEMPTS).unwrap();
        assert_eq!(show_calls().len(), shown_before_quit);

        let while_quitting = Rect::new(240.0, 45.0, 760.0, 600.0);
        transport.fail_shows.lock().clear();
        transport
            .fail_shows
            .lock()
            .push_back("failure while quitting".into());
        app.page_slots(
            window.clone(),
            vec![(tab.clone(), while_quitting)],
            Vec::new(),
        );
        pump_all();
        assert!(app.bridge.lock().page_slot_retries.contains_key(&window));
        app.shutting_down.store(true, Ordering::Release);
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && app.bridge.lock().page_slot_retries.contains_key(&window)
        {
            std::thread::sleep(Duration::from_millis(10));
            pump_all();
        }
        assert!(
            !app.bridge.lock().page_slot_retries.contains_key(&window),
            "a retry that fires while quitting gives its slot back"
        );
        app.shutting_down.store(false, Ordering::Release);

        let after_cancel = Rect::new(240.0, 45.0, 780.0, 620.0);
        transport
            .fail_shows
            .lock()
            .push_back("failure after the quit was cancelled".into());
        app.page_slots(window.clone(), vec![(tab, after_cancel)], Vec::new());
        pump_all();
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && show_calls().len() < shown_before_quit + 3 {
            std::thread::sleep(Duration::from_millis(10));
            pump_all();
        }
        let shows = show_calls();
        assert_eq!(shows.len(), shown_before_quit + 3);
        assert_eq!(shows[shown_before_quit + 2]["width"], json!(780.0));
        assert!(!app.bridge.lock().page_slot_retries.contains_key(&window));
    }

    #[test]
    fn desktop_reconcile_places_unchanged_slot_when_opening_tab_becomes_live() {
        use ardia_engine::NativeWindowHandle;
        use ardia_engine::desktop::{DesktopEngine, DesktopTransport, Done, Sink};
        use ardia_engine::services::{SecretValue, ServiceArgs, ServiceName};
        use ardia_ui::UiHost;
        use parking_lot::Mutex;
        use std::sync::atomic::AtomicUsize;

        struct DeferredOpenTransport {
            calls: Mutex<Vec<(String, Value)>>,
            held_creates: Mutex<Vec<Done>>,
            next_tab: AtomicUsize,
        }

        impl DesktopTransport for DeferredOpenTransport {
            fn backend(&self) -> EngineBackend {
                EngineBackend::Linux
            }
            fn has_host_calls(&self) -> bool {
                true
            }
            fn host_call(&self, verb: &str, args: &Value, _window: u64, done: Done) {
                self.calls.lock().push((verb.to_owned(), args.clone()));
                if verb == "tab.create" {
                    self.held_creates.lock().push(done);
                    return;
                }
                done(Ok(json!({ "ok": true })));
            }
            fn engine_call(
                &self,
                _name: &ServiceName,
                _profile: &str,
                _args: ServiceArgs,
            ) -> Reply<Value> {
                Reply::ready(Ok(json!({})))
            }
            fn engine_call_secret(
                &self,
                _name: &ServiceName,
                _profile: &str,
                _args: ServiceArgs,
            ) -> Reply<SecretValue> {
                Reply::ready(Ok(SecretValue::new(json!({}))))
            }
            fn install_sink(&self, _sink: Sink) -> ardia_engine::EngineResult<()> {
                Ok(())
            }
            fn abandon_host_calls(&self) {}
            fn cancel_service_calls(&self) {}
        }

        let transport = Arc::new(DeferredOpenTransport {
            calls: Mutex::new(Vec::new()),
            held_creates: Mutex::new(Vec::new()),
            next_tab: AtomicUsize::new(0),
        });
        struct SharedTransport(Arc<DeferredOpenTransport>);
        impl DesktopTransport for SharedTransport {
            fn backend(&self) -> EngineBackend {
                self.0.backend()
            }
            fn has_host_calls(&self) -> bool {
                self.0.has_host_calls()
            }
            fn host_call(&self, verb: &str, args: &Value, window: u64, done: Done) {
                self.0.host_call(verb, args, window, done);
            }
            fn engine_call(
                &self,
                name: &ServiceName,
                profile: &str,
                args: ServiceArgs,
            ) -> Reply<Value> {
                self.0.engine_call(name, profile, args)
            }
            fn engine_call_secret(
                &self,
                name: &ServiceName,
                profile: &str,
                args: ServiceArgs,
            ) -> Reply<SecretValue> {
                self.0.engine_call_secret(name, profile, args)
            }
            fn install_sink(&self, sink: Sink) -> ardia_engine::EngineResult<()> {
                self.0.install_sink(sink)
            }
            fn abandon_host_calls(&self) {
                self.0.abandon_host_calls();
            }
            fn cancel_service_calls(&self) {
                self.0.cancel_service_calls();
            }
        }

        #[allow(clippy::arc_with_non_send_sync)]
        let engine: Arc<dyn BrowserEngine> =
            Arc::new(DesktopEngine::new(SharedTransport(transport.clone())).unwrap());
        engine.run_with_args(&[]).unwrap();
        let store = Arc::new(ardia_state::BrowserStore::in_memory(
            BrowserState::from_session(
                ardia_state::persistence::session::SessionData::fresh(Default::default()),
                1_795_000_000_000,
            ),
            ardia_state::ids::IdGen::with_launch("slot-opening"),
        ));
        let app = AppCoordinator::new(
            store,
            engine,
            crate::coordinator::CoordinatorConfig {
                scratch: true,
                ..Default::default()
            },
        );
        app.set_waker(|| {});
        app.start();
        let window = app.store().snapshot().window_order[0].clone();
        let frame = Rect::new(240.0, 45.0, 700.0, 560.0);
        app.attach_app_window(
            &window,
            NativeWindowHandle(std::ptr::dangling_mut::<std::ffi::c_void>()),
            frame,
        );
        let tab = app
            .dispatch_action(Action::NewTab {
                window: window.clone(),
                tab: ardia_state::actions::NewTab {
                    url: Some("https://slot-opening.test/".into()),
                    ..Default::default()
                },
            })
            .unwrap()
            .tab
            .unwrap();
        let pump_all = || {
            for _ in 0..8 {
                if app.pump().rounds == 0 {
                    break;
                }
            }
        };
        let show_calls = || {
            transport
                .calls
                .lock()
                .iter()
                .filter(|(verb, _)| verb == "tab.show")
                .map(|(_, args)| args.clone())
                .collect::<Vec<_>>()
        };

        app.page_slots(window.clone(), vec![(tab.clone(), frame)], Vec::new());
        pump_all();
        assert_eq!(transport.held_creates.lock().len(), 1);
        for _ in 0..(PAGE_SLOT_ATTEMPTS + 2) {
            app.reconcile();
        }
        assert!(show_calls().is_empty());
        assert!(!app.bridge.lock().page_slot_retries.contains_key(&window));
        assert!(!app.bridge.lock().engine_active.contains_key(&window));

        let finish_create = transport.held_creates.lock().pop().unwrap();
        let id = transport.next_tab.fetch_add(1, Ordering::Relaxed) + 1;
        finish_create(Ok(json!({ "tab": id })));
        pump_all();

        let shows = show_calls();
        assert_eq!(shows.len(), 1);
        assert_eq!(shows[0]["visible"], json!(true));
        assert_eq!(shows[0]["width"], json!(700.0));
        assert_eq!(shows[0]["height"], json!(560.0));
        let live_tab = app.engine_tab(&tab);
        assert!(live_tab.is_some());
        let active = app.bridge.lock().engine_active.get(&window).copied();
        assert_eq!(active, live_tab);
    }

    #[test]
    fn a_restore_from_before_close_cannot_load_a_pins_previous_url() {
        let world = World::new(1);
        let tab = &world.hidden[0];
        let old_url = "https://away.example/";
        world
            .app
            .dispatch_action(Action::SetPin {
                tab: tab.clone(),
                pin: Some(ardia_state::model::TabPin::Row),
            })
            .unwrap();
        let pinned = world.app.store().snapshot().tabs[tab].url.clone();
        world
            .app
            .dispatch_action(Action::Navigate {
                tab: tab.clone(),
                input: old_url.into(),
            })
            .unwrap();
        world.pump();
        let profile = world.app.store().snapshot().tabs[tab].profile_id.clone();
        assert_eq!(world.app.store().snapshot().tabs[tab].url, old_url);
        world.app.unbind_tab(tab);

        let consumed = Arc::new(AtomicBool::new(false));
        let consumed_by_take = consumed.clone();
        world
            .engine
            .set_service_handler("ac_tab_restore_take", move |_, args| {
                let keep = args["keep"].as_bool().unwrap_or(false);
                consumed_by_take.store(!keep, Ordering::Relaxed);
                Ok(json!({ "state": json!([old_url]).to_string(), "entry": 41 }))
            });
        let consumed_by_forget = consumed.clone();
        world
            .engine
            .set_service_handler("ac_tab_restore_forget", move |_, _| {
                consumed_by_forget.store(true, Ordering::Relaxed);
                Ok(json!({}))
            });
        world.engine.gate().hold_services(&["ac_tab_restore_take"]);
        let engine: Arc<dyn BrowserEngine> = world.engine.clone();
        world
            .app
            .restore_through_engine(tab, "old-history", &profile, &engine);
        let held = world.engine.gate().held();
        assert_eq!(held.len(), 1);

        world
            .app
            .dispatch_action(Action::CloseTabs {
                tabs: vec![tab.clone()],
                last_closes_window: false,
            })
            .unwrap();
        assert!(world.app.store().snapshot().tabs[tab].page.is_asleep());
        world
            .app
            .dispatch_action(Action::ActivateTab { tab: tab.clone() })
            .unwrap();
        assert!(world.engine.gate().release(held[0].id));
        world.app.poll_parked();
        world.pump();

        let info = world.engine.tab_info(world.engine_tab(tab)).unwrap();
        assert_eq!(info.url, pinned);
        assert!(!consumed.load(Ordering::Relaxed));
    }

    #[test]
    fn mismatched_profile_path_counts_as_a_load_failure() {
        let world = World::new(1);
        let work = world
            .app
            .dispatch_action(Action::CreateProfile {
                name: "Work".into(),
                color: None,
                icon: None,
            })
            .unwrap()
            .profile
            .expect("work profile");
        let default_engine = world.engine.default_profile().unwrap();
        let wait_id = 77;
        world
            .app
            .bridge
            .lock()
            .profile_waits
            .insert(work.clone(), wait_id);
        world.app.profile_ready(
            &work,
            wait_id,
            ExpectedProfile::Regular(work.as_str().to_owned()),
            Ok(default_engine),
        );
        assert_eq!(
            world.app.bridge.lock().profile_failures.get(&work).copied(),
            Some(1),
            "a mismatched profile path basename must count toward the retry limit"
        );
        assert_eq!(world.app.engine_profile(&work), None);
    }

    #[test]
    fn reload_recovers_unmaterialized_tab_after_profile_failures_and_stale_profile() {
        use ardia_ui::UiHost;
        let started = crate::telemetry::test_client::start_isolated(true);
        let consent = ardia_telemetry::consent_now();
        let world = World::new(1);
        let window = world.app.store().snapshot().window_order[0].clone();
        let work = world
            .app
            .dispatch_action(Action::CreateProfile {
                name: "Profile 2".into(),
                color: None,
                icon: None,
            })
            .unwrap()
            .profile
            .expect("secondary profile");
        world
            .app
            .dispatch_action(Action::SwitchProfile {
                window: window.clone(),
                profile: work.clone(),
            })
            .unwrap();
        let tab = world
            .app
            .dispatch_action(Action::NewTab {
                window,
                tab: ardia_state::actions::NewTab {
                    url: Some("https://x.com/?lang=en".into()),
                    profile: Some(work.clone()),
                    ..Default::default()
                },
            })
            .unwrap()
            .tab
            .expect("pinned tab");
        world
            .app
            .dispatch_action(Action::PinTabs {
                tabs: vec![tab.clone()],
                pin: Some(ardia_state::model::TabPin::Tile { folder: None }),
            })
            .unwrap();
        world.pump();
        let old_engine_profile = world.app.engine_profile(&work).expect("profile loaded");
        let work_tabs: Vec<TabId> = world
            .app
            .store()
            .snapshot()
            .tabs
            .values()
            .filter(|listed| listed.profile_id == work)
            .map(|listed| listed.id.clone())
            .collect();
        for work_tab in &work_tabs {
            if let Some(engine_tab) = world.app.engine_tab(work_tab) {
                world.app.unbind_tab(work_tab);
                let _ = world.engine.close_now(engine_tab);
            }
        }
        assert_eq!(
            world.engine.unload_idle_profile(old_engine_profile),
            Ok("released".into())
        );
        assert!(engine_profile_gone(
            world.engine.as_ref(),
            old_engine_profile
        ));
        {
            let mut bridge = world.app.bridge.lock();
            bridge
                .profile_failures
                .insert(work.clone(), PROFILE_ATTEMPTS);
            bridge
                .stale_profile_recoveries
                .insert(work.clone(), PROFILE_ATTEMPTS);
        }
        assert_eq!(world.app.engine_tab(&tab), None);

        let _ = ardia_telemetry::counts::take(consent.as_ref());
        world.app.reload(tab.clone(), false);
        world.pump();

        let recovered_tab = world
            .app
            .engine_tab(&tab)
            .expect("reload must clear transient failures and materialize the tab");
        assert_eq!(
            world.engine.tab_info(recovered_tab).unwrap().url,
            "https://x.com/?lang=en"
        );
        assert!(!world.app.bridge.lock().profile_failures.contains_key(&work));
        assert!(
            !world
                .app
                .bridge
                .lock()
                .stale_profile_recoveries
                .contains_key(&work)
        );
        let counts = ardia_telemetry::counts::take(consent.as_ref());
        assert_eq!(
            counts
                .get("stale_engine_profiles_recovered")
                .and_then(Value::as_u64),
            Some(1)
        );
        drop(started);
    }

    #[test]
    fn reload_does_not_materialize_asleep_tab_without_engine_tab() {
        use ardia_ui::UiHost;
        let world = World::new(1);
        let tab = world.hidden[0].clone();
        let old_engine_tab = world.app.engine_tab(&tab).expect("hidden tab materialized");
        world.app.dispatch_quietly(Action::SleepTabs {
            tabs: vec![tab.clone()],
        });
        world.app.unbind_tab(&tab);
        let _ = world.engine.close_now(old_engine_tab);
        world.pump();
        assert!(world.app.store().snapshot().tabs[&tab].page.is_asleep());
        assert_eq!(world.app.engine_tab(&tab), None);

        world.app.reload(tab.clone(), false);
        world.pump();

        assert!(world.app.store().snapshot().tabs[&tab].page.is_asleep());
        assert_eq!(world.app.engine_tab(&tab), None);
    }

    #[test]
    fn engine_profile_gone_only_flags_destroyed_or_unknown_profiles() {
        let engine = ardia_engine::MockBrowserEngine::started();
        let work = futures::executor::block_on(engine.load_profile("Profile work")).unwrap();
        let live_info = engine.profile_info(work).unwrap();
        assert!(!engine_profile_gone(&engine, work));
        assert_eq!(
            profile_info_status(&Ok(live_info.clone())),
            ProfileStatus::Live
        );
        assert_eq!(
            profile_info_status(&Ok(ardia_engine::ProfileInfo {
                destroyed: true,
                ..live_info
            })),
            ProfileStatus::Gone
        );
        assert_eq!(
            profile_info_status(&Err(EngineError::UnknownProfile(work))),
            ProfileStatus::Gone
        );
        assert_eq!(
            profile_info_status(&Err(EngineError::NotStarted)),
            ProfileStatus::Indeterminate
        );
        assert_eq!(
            profile_info_status(&Err(EngineError::Cancelled)),
            ProfileStatus::Indeterminate
        );
        assert_eq!(
            profile_info_status(&Err(EngineError::Failed("transient".into()))),
            ProfileStatus::Indeterminate
        );
        assert_eq!(engine.unload_idle_profile(work), Ok("released".into()));
        assert!(engine_profile_gone(&engine, work));
    }

    #[test]
    fn the_engine_new_tab_mark_ends_with_its_engine_tab() {
        let world = World::new(1);
        let tab = world.hidden[0].clone();
        let engine_tab = world.engine_tab(&tab);
        let window = world.app.store().snapshot().tabs[&tab].window_id.clone();
        world.app.bridge.lock().engine_new_tabs.insert(tab.clone());
        world.app.unbind_tab(&tab);
        assert!(!world.app.shows_engine_new_tab(&tab), "unbound");
        world.app.bridge.lock().engine_new_tabs.insert(tab.clone());
        world.app.bind_tab(&tab, engine_tab, &window);
        assert!(!world.app.shows_engine_new_tab(&tab), "bound to a new page");
        world.app.bridge.lock().engine_new_tabs.insert(tab.clone());
        world.app.bind_tab(&tab, engine_tab, &window);
        assert!(
            world.app.shows_engine_new_tab(&tab),
            "the same page keeps it"
        );
    }

    #[test]
    fn reload_recovers_unbound_tab_with_internal_saved_url_and_pending_web_navigation() {
        use ardia_ui::UiHost;
        let world = World::new(1);
        let window = world.app.store().snapshot().window_order[0].clone();
        let tab = world
            .app
            .dispatch_action(Action::NewTab {
                window,
                tab: ardia_state::actions::NewTab {
                    url: Some("ardia://history".into()),
                    ..Default::default()
                },
            })
            .unwrap()
            .tab
            .expect("internal tab");
        assert!(ardia_ui::InternalPage::of(&world.app.store().snapshot().tabs[&tab].url).is_some());
        world.pump();
        if let Some(engine_tab) = world.app.engine_tab(&tab) {
            world.app.unbind_tab(&tab);
            let _ = world.engine.close_now(engine_tab);
        }
        world
            .app
            .bridge
            .lock()
            .profile_failures
            .insert(ProfileId::default_profile(), PROFILE_ATTEMPTS);
        world.app.dispatch_quietly(Action::Navigate {
            tab: tab.clone(),
            input: "https://example.com/after-internal".into(),
        });
        assert_eq!(world.app.engine_tab(&tab), None);
        assert_eq!(
            world.app.store().snapshot().tabs[&tab]
                .live
                .navigation
                .as_deref(),
            Some("https://example.com/after-internal")
        );

        world.app.reload(tab.clone(), false);
        world.pump();

        let recovered = world
            .app
            .engine_tab(&tab)
            .expect("reload must materialize a pending web navigation over an internal saved URL");
        assert_eq!(
            world.engine.tab_info(recovered).unwrap().url,
            "https://example.com/after-internal"
        );
    }

    #[test]
    fn hard_reload_bypasses_cache_after_unmaterialized_tab_binds() {
        use ardia_engine::mock::MockCall;
        use ardia_ui::UiHost;
        let world = World::new(1);
        let window = world.app.store().snapshot().window_order[0].clone();
        let tab = world
            .app
            .dispatch_action(Action::NewTab {
                window,
                tab: ardia_state::actions::NewTab {
                    url: Some("https://example.com/hard".into()),
                    ..Default::default()
                },
            })
            .unwrap()
            .tab
            .expect("tab");
        world.pump();
        let old = world.app.engine_tab(&tab).expect("materialized");
        world.app.unbind_tab(&tab);
        let _ = world.engine.close_now(old);
        assert_eq!(world.app.engine_tab(&tab), None);

        world.app.reload(tab.clone(), true);
        world.pump();

        let recovered = world.app.engine_tab(&tab).expect("re-materialized");
        assert!(
            world
                .engine
                .calls()
                .contains(&MockCall::Tab(recovered, TabCommand::ReloadIgnoringCache)),
            "hard reload on an unmaterialized tab must issue ReloadIgnoringCache once bound"
        );
    }

    #[test]
    fn late_stale_profile_recovery_for_old_generation_does_not_evict_replacement() {
        let world = World::new(1);
        let work = world
            .app
            .dispatch_action(Action::CreateProfile {
                name: "Profile 2".into(),
                color: None,
                icon: None,
            })
            .unwrap()
            .profile
            .expect("secondary profile");
        let _ = world.app.resolve_profile(&work);
        world.pump();
        let gen_b = world.app.engine_profile(&work).expect("profile loaded");
        let old_gen_a = world.engine.default_profile().unwrap();
        assert_ne!(old_gen_a, gen_b);

        world.app.recover_stale_engine_profile(old_gen_a, &work);

        assert_eq!(world.app.engine_profile(&work), Some(gen_b));
        assert!(
            !world
                .app
                .bridge
                .lock()
                .stale_profile_recoveries
                .contains_key(&work)
        );
    }

    #[test]
    fn background_tab_bind_does_not_reset_stale_profile_recoveries() {
        let world = World::new(1);
        let window = world.app.store().snapshot().window_order[0].clone();
        let bg = world.hidden[0].clone();
        let profile = world.app.store().snapshot().tabs[&bg].profile_id.clone();
        let engine_profile = world.app.engine_profile(&profile).expect("profile loaded");
        let engine_window = world.app.engine_window(&window).expect("engine window");
        world
            .app
            .bridge
            .lock()
            .stale_profile_recoveries
            .insert(profile.clone(), 2);
        let extra = world
            .engine
            .open_tab(
                engine_window,
                OpenTab {
                    url: "https://example.com/bg-bind".into(),
                    profile: engine_profile,
                    foreground: false,
                },
            )
            .unwrap();

        world
            .app
            .bind_tab_in(&bg, extra, &window, Some(engine_profile));

        assert_eq!(
            world
                .app
                .bridge
                .lock()
                .stale_profile_recoveries
                .get(&profile)
                .copied(),
            Some(2)
        );
    }

    #[test]
    fn reload_skips_unbound_tab_while_window_is_closing() {
        use ardia_ui::UiHost;
        let world = World::new(1);
        let window = world.app.store().snapshot().window_order[0].clone();
        let tab = world.front.clone();
        let profile = world.app.store().snapshot().tabs[&tab].profile_id.clone();
        let old = world.app.engine_tab(&tab).expect("front materialized");
        let engine_window = world.app.engine_window(&window).expect("engine window");
        let engine_profile = world.app.engine_profile(&profile).expect("profile");
        world.app.forget_engine_profile(engine_profile);
        world
            .app
            .bridge
            .lock()
            .profile_failures
            .insert(profile.clone(), PROFILE_ATTEMPTS);
        world.app.unbind_tab(&tab);
        let _ = world.engine.close_now(old);
        world.pump();
        assert_eq!(world.app.engine_tab(&tab), None);
        world
            .app
            .bridge
            .lock()
            .closing_windows
            .insert(engine_window, crate::counted::token());

        world.app.reload(tab.clone(), true);
        world.pump();

        assert_eq!(world.app.engine_tab(&tab), None);
        assert_eq!(
            world
                .app
                .bridge
                .lock()
                .profile_failures
                .get(&profile)
                .copied(),
            Some(PROFILE_ATTEMPTS)
        );
        assert!(!world.app.bridge.lock().hard_reload_on_bind.contains(&tab));
    }

    #[test]
    fn reload_materializes_background_idle_tab_with_url() {
        use ardia_engine::mock::MockCall;
        use ardia_ui::UiHost;
        let world = World::new(1);
        let window = world.app.store().snapshot().window_order[0].clone();
        let bg = world
            .app
            .dispatch_action(Action::NewTab {
                window,
                tab: ardia_state::actions::NewTab {
                    url: Some("https://example.com/bg-idle".into()),
                    background: true,
                    ..Default::default()
                },
            })
            .unwrap()
            .tab
            .expect("bg idle tab");
        world.pump();
        if let Some(old) = world.app.engine_tab(&bg) {
            world.app.unbind_tab(&bg);
            let _ = world.engine.close_now(old);
        }
        world.app.dispatch_quietly(Action::ForgetPages {
            tabs: vec![bg.clone()],
        });
        world.pump();
        assert_eq!(
            world.app.store().snapshot().tabs[&bg].page.kind,
            PageKind::Idle
        );
        assert_eq!(world.app.engine_tab(&bg), None);

        world.app.reload(bg.clone(), true);
        world.pump();

        let opened = world
            .app
            .engine_tab(&bg)
            .expect("reload must materialize an unbound background Idle tab with a URL");
        assert_eq!(
            world.engine.tab_info(opened).unwrap().url,
            "https://example.com/bg-idle"
        );
        assert!(
            world
                .engine
                .calls()
                .contains(&MockCall::Tab(opened, TabCommand::ReloadIgnoringCache))
        );
    }

    #[test]
    fn transient_profile_probe_error_during_tab_close_keeps_open_tab_row() {
        let world = World::new(1);
        let tab = world.hidden[0].clone();
        let profile = world.app.store().snapshot().tabs[&tab].profile_id.clone();
        let engine_profile = world.app.engine_profile(&profile).expect("profile loaded");
        let engine_tab = world.app.engine_tab(&tab).expect("hidden tab materialized");
        world.engine.fail_profile_info(
            engine_profile,
            Some(EngineError::BadReply("transient probe failure".into())),
        );

        world.engine.close_now(engine_tab).unwrap();
        world.pump();

        assert!(
            world.app.store().snapshot().tab(tab.as_str()).is_some(),
            "transient profile_info error must not remove an open tab row"
        );
        assert_eq!(world.app.engine_profile(&profile), Some(engine_profile));
        world.engine.fail_profile_info(engine_profile, None);
    }

    #[test]
    fn hard_reload_survives_deferred_desktop_open_until_tab_inserted() {
        use ardia_engine::mock::MockCall;
        use ardia_ui::UiHost;
        let world = World::new(1);
        let tab = world.front.clone();
        let old = world.app.engine_tab(&tab).expect("front materialized");
        world.app.unbind_tab(&tab);
        let _ = world.engine.close_now(old);
        world.engine.defer_tab_opens(true);

        world.app.reload(tab.clone(), true);
        world.pump();

        let opening = world.app.engine_tab(&tab).expect("bound while opening");
        assert!(world.app.bridge.lock().hard_reload_on_bind.contains(&tab));
        assert!(
            !world
                .engine
                .calls()
                .contains(&MockCall::Tab(opening, TabCommand::ReloadIgnoringCache))
        );

        world.engine.finish_tab_open(opening);
        world.pump();

        assert!(!world.app.bridge.lock().hard_reload_on_bind.contains(&tab));
        assert!(
            world
                .engine
                .calls()
                .contains(&MockCall::Tab(opening, TabCommand::ReloadIgnoringCache))
        );
    }

    #[test]
    fn single_stale_profile_id_does_not_consume_two_recovery_attempts() {
        let world = World::new(0);
        let window = world.app.store().snapshot().window_order[0].clone();
        let work = world
            .app
            .dispatch_action(Action::CreateProfile {
                name: "Work".into(),
                color: None,
                icon: None,
            })
            .unwrap()
            .profile
            .expect("work profile");
        world
            .app
            .dispatch_action(Action::SwitchProfile {
                window: window.clone(),
                profile: work.clone(),
            })
            .unwrap();
        world.pump();
        let bg = world
            .app
            .dispatch_action(Action::NewTab {
                window: window.clone(),
                tab: ardia_state::actions::NewTab {
                    url: Some("https://example.com/saved-bg".into()),
                    background: true,
                    ..Default::default()
                },
            })
            .unwrap()
            .tab
            .expect("background tab");
        world.pump();
        world
            .app
            .dispatch_action(Action::SwitchProfile {
                window,
                profile: ProfileId::default_profile(),
            })
            .unwrap();
        world.pump();
        let dead_profile = world.app.engine_profile(&work).expect("work loaded");
        let work_tabs: Vec<TabId> = world
            .app
            .store()
            .snapshot()
            .tabs
            .values()
            .filter(|listed| listed.profile_id == work)
            .map(|listed| listed.id.clone())
            .collect();
        for work_tab in &work_tabs {
            if let Some(engine_tab) = world.app.engine_tab(work_tab) {
                world.app.unbind_tab(work_tab);
                let _ = world.engine.close_now(engine_tab);
            }
        }
        assert_eq!(
            world.engine.unload_idle_profile(dead_profile),
            Ok("released".into())
        );
        world
            .app
            .bridge
            .lock()
            .stale_profile_recoveries
            .insert(work.clone(), PROFILE_ATTEMPTS - 1);

        world.app.reconcile();
        assert_eq!(
            world
                .app
                .bridge
                .lock()
                .stale_profile_recoveries
                .get(&work)
                .copied(),
            Some(PROFILE_ATTEMPTS)
        );
        assert!(!world.app.bridge.lock().profile_failures.contains_key(&work));

        world.pump();

        assert!(
            world.app.engine_tab(&bg).is_some(),
            "one dead EngineProfileId must consume only one recovery attempt and still materialize"
        );

        let second_dead = world.app.engine_profile(&work).expect("work reloaded");
        world
            .app
            .bridge
            .lock()
            .stale_profile_recoveries
            .insert(work.clone(), PROFILE_ATTEMPTS - 1);
        world.app.recover_stale_engine_profile(second_dead, &work);
        world.app.recover_stale_engine_profile(second_dead, &work);
        assert_eq!(
            world
                .app
                .bridge
                .lock()
                .stale_profile_recoveries
                .get(&work)
                .copied(),
            Some(PROFILE_ATTEMPTS)
        );
        assert!(!world.app.bridge.lock().profile_failures.contains_key(&work));
    }

    #[test]
    fn reload_recovers_private_tab_when_original_profile_handle_is_stale() {
        use ardia_ui::UiHost;
        let world = World::new(0);
        let window = world.app.store().snapshot().window_order[0].clone();
        let work = world
            .app
            .dispatch_action(Action::CreateProfile {
                name: "Work".into(),
                color: None,
                icon: None,
            })
            .unwrap()
            .profile
            .expect("work profile");
        world
            .app
            .dispatch_action(Action::SwitchProfile {
                window,
                profile: work.clone(),
            })
            .unwrap();
        world.pump();
        let private_window = world
            .app
            .dispatch_action(Action::OpenWindow {
                kind: WindowKind::Incognito,
                profile: Some(work.clone()),
                url: Some("https://private.example/stale".into()),
                frame: None,
            })
            .unwrap()
            .window
            .expect("private window");
        world.pump();
        let (private_profile, private_tab) = {
            let state = world.app.store().snapshot();
            let listed = state
                .window(private_window.as_str())
                .expect("private window");
            (listed.profile_id.clone(), listed.tab_ids[0].clone())
        };
        assert!(private_profile.is_incognito());
        assert!(world.app.engine_tab(&private_tab).is_some());

        let stale_both = || {
            let old_work = world.app.engine_profile(&work).expect("work loaded");
            let old_private = world
                .app
                .engine_profile(&private_profile)
                .expect("private loaded");
            let tabs_to_unbind: Vec<TabId> = world
                .app
                .store()
                .snapshot()
                .tabs
                .values()
                .filter(|listed| listed.profile_id == work || listed.profile_id == private_profile)
                .map(|listed| listed.id.clone())
                .collect();
            for tab in &tabs_to_unbind {
                if let Some(engine_tab) = world.app.engine_tab(tab) {
                    world.app.unbind_tab(tab);
                    let _ = world.engine.close_now(engine_tab);
                }
            }
            world.app.forget_engine_profile(old_private);
            let _ = world.engine.release_profile(old_private);
            assert_eq!(
                world.engine.unload_idle_profile(old_work),
                Ok("released".into())
            );
            assert_eq!(world.app.engine_profile(&private_profile), None);
            assert_eq!(world.app.engine_profile(&work), Some(old_work));
            old_work
        };

        let before_first_gen = world.app.bridge.lock().profile_generation(&work);
        let _ = stale_both();
        let _ = world.app.resolve_profile(&private_profile);
        world.pump();
        let first_recovered_work = world.app.engine_profile(&work).expect("work recovered");
        assert!(!engine_profile_gone(
            world.engine.as_ref(),
            first_recovered_work
        ));
        assert!(world.app.bridge.lock().profile_generation(&work) > before_first_gen);
        assert!(
            world.app.engine_tab(&private_tab).is_some(),
            "off_the_record_profile UnknownProfile must recover the stale original profile"
        );

        let before_second_gen = world.app.bridge.lock().profile_generation(&work);
        let _ = stale_both();
        world
            .app
            .bridge
            .lock()
            .profile_failures
            .insert(private_profile.clone(), PROFILE_ATTEMPTS);
        world.app.reload(private_tab.clone(), false);
        world.pump();
        let second_recovered_work = world.app.engine_profile(&work).expect("work recovered");
        assert!(!engine_profile_gone(
            world.engine.as_ref(),
            second_recovered_work
        ));
        assert!(world.app.bridge.lock().profile_generation(&work) > before_second_gen);
        let recovered = world
            .app
            .engine_tab(&private_tab)
            .expect("reload must recover a private tab when its original profile handle is stale");
        assert_eq!(
            world.engine.tab_info(recovered).unwrap().url,
            "https://private.example/stale"
        );
    }

    #[test]
    fn sleeping_tab_clears_queued_hard_reload() {
        use ardia_engine::mock::MockCall;
        use ardia_ui::UiHost;
        let world = World::new(1);
        let tab = world.hidden[0].clone();
        let old = world.app.engine_tab(&tab).expect("hidden tab materialized");
        world.app.unbind_tab(&tab);
        let _ = world.engine.close_now(old);
        world.engine.defer_tab_opens(true);

        world.app.reload(tab.clone(), true);
        world.pump();
        assert!(world.app.bridge.lock().hard_reload_on_bind.contains(&tab));

        world
            .app
            .dispatch_action(Action::SleepTabs {
                tabs: vec![tab.clone()],
            })
            .unwrap();
        assert!(!world.app.bridge.lock().hard_reload_on_bind.contains(&tab));

        world.engine.defer_tab_opens(false);
        world
            .app
            .dispatch_action(Action::ActivateTab { tab: tab.clone() })
            .unwrap();
        world.pump();

        let woke = world.app.engine_tab(&tab).expect("woken tab bound");
        assert!(
            !world
                .engine
                .calls()
                .contains(&MockCall::Tab(woke, TabCommand::ReloadIgnoringCache))
        );
    }

    #[test]
    fn provisional_desktop_bind_does_not_clear_stale_profile_recoveries() {
        let world = World::new(1);
        let tab = world.front.clone();
        let profile = world.app.store().snapshot().tabs[&tab].profile_id.clone();
        let old = world.app.engine_tab(&tab).expect("front materialized");
        world.app.unbind_tab(&tab);
        let _ = world.engine.close_now(old);
        world
            .app
            .bridge
            .lock()
            .stale_profile_recoveries
            .insert(profile.clone(), 2);
        world.engine.defer_tab_opens(true);

        world.app.reconcile();

        let opening = world.app.engine_tab(&tab).expect("provisional tab bound");
        assert_eq!(world.engine.tab_info(opening).unwrap().tab_id, 0);
        assert_eq!(
            world
                .app
                .bridge
                .lock()
                .stale_profile_recoveries
                .get(&profile)
                .copied(),
            Some(2)
        );

        world.engine.finish_tab_open(opening);
        world.pump();

        assert!(
            !world
                .app
                .bridge
                .lock()
                .stale_profile_recoveries
                .contains_key(&profile)
        );
    }

    #[test]
    fn late_incognito_unknown_profile_reply_after_replacement_schedules_reconcile() {
        let world = World::new(0);
        let window = world.app.store().snapshot().window_order[0].clone();
        let work = world
            .app
            .dispatch_action(Action::CreateProfile {
                name: "Work".into(),
                color: None,
                icon: None,
            })
            .unwrap()
            .profile
            .expect("work profile");
        world
            .app
            .dispatch_action(Action::SwitchProfile {
                window,
                profile: work.clone(),
            })
            .unwrap();
        world.pump();
        let private_window = world
            .app
            .dispatch_action(Action::OpenWindow {
                kind: WindowKind::Incognito,
                profile: Some(work.clone()),
                url: Some("https://private.example/late".into()),
                frame: None,
            })
            .unwrap()
            .window
            .expect("private window");
        world.pump();
        let (private_profile, private_tab, expected_folder) = {
            let state = world.app.store().snapshot();
            let listed = state
                .window(private_window.as_str())
                .expect("private window");
            (
                listed.profile_id.clone(),
                listed.tab_ids[0].clone(),
                state.engine_profile(&work),
            )
        };
        let old_private = world
            .app
            .engine_profile(&private_profile)
            .expect("private loaded");
        if let Some(engine_tab) = world.app.engine_tab(&private_tab) {
            world.app.unbind_tab(&private_tab);
            let _ = world.engine.close_now(engine_tab);
        }
        world.app.forget_engine_profile(old_private);
        let _ = world.engine.release_profile(old_private);
        let stale_gen_a = world.engine.default_profile().unwrap();
        let live_gen_b = world.app.engine_profile(&work).expect("work live");
        assert_ne!(stale_gen_a, live_gen_b);
        let wait_id = {
            let mut bridge = world.app.bridge.lock();
            bridge.next_profile_wait = bridge.next_profile_wait.wrapping_add(1).max(1);
            let id = bridge.next_profile_wait;
            bridge.profile_waits.insert(private_profile.clone(), id);
            id
        };
        world.pump();
        assert_eq!(world.app.engine_tab(&private_tab), None);

        world.app.profile_ready(
            &private_profile,
            wait_id,
            ExpectedProfile::Private {
                original: work.clone(),
                original_engine: stale_gen_a,
                expected_folder,
            },
            Err(EngineError::UnknownProfile(stale_gen_a)),
        );
        world.pump();

        assert_eq!(world.app.engine_profile(&work), Some(live_gen_b));
        let recovered = world
            .app
            .engine_tab(&private_tab)
            .expect("late UnknownProfile reply must mark dirty so private tab recovers");
        assert_eq!(
            world.engine.tab_info(recovered).unwrap().url,
            "https://private.example/late"
        );
    }

    #[test]
    fn hard_reload_during_deferred_open_after_regular_reload_flushes_when_inserted() {
        use ardia_engine::mock::MockCall;
        use ardia_ui::UiHost;
        let world = World::new(1);
        let tab = world.front.clone();
        let old = world.app.engine_tab(&tab).expect("front materialized");
        world.app.unbind_tab(&tab);
        let _ = world.engine.close_now(old);
        world.engine.defer_tab_opens(true);

        world.app.reload(tab.clone(), false);
        world.pump();
        let opening = world.app.engine_tab(&tab).expect("provisional tab bound");
        assert!(!world.app.bridge.lock().hard_reload_on_bind.contains(&tab));

        world.app.reload(tab.clone(), true);
        assert!(world.app.bridge.lock().hard_reload_on_bind.contains(&tab));
        assert!(
            !world
                .engine
                .calls()
                .contains(&MockCall::Tab(opening, TabCommand::ReloadIgnoringCache))
        );

        world.engine.finish_tab_open(opening);
        world.pump();

        assert!(!world.app.bridge.lock().hard_reload_on_bind.contains(&tab));
        assert!(
            world
                .engine
                .calls()
                .contains(&MockCall::Tab(opening, TabCommand::ReloadIgnoringCache))
        );
    }

    #[test]
    fn hard_reload_survives_stale_profile_close_before_tab_will_close_is_pumped() {
        use ardia_engine::mock::MockCall;
        use ardia_ui::UiHost;
        let world = World::new(0);
        let window = world.app.store().snapshot().window_order[0].clone();
        let work = world
            .app
            .dispatch_action(Action::CreateProfile {
                name: "Work".into(),
                color: None,
                icon: None,
            })
            .unwrap()
            .profile
            .expect("work profile");
        world
            .app
            .dispatch_action(Action::SwitchProfile {
                window: window.clone(),
                profile: work.clone(),
            })
            .unwrap();
        world.pump();
        let tab = world
            .app
            .dispatch_action(Action::NewTab {
                window,
                tab: ardia_state::actions::NewTab {
                    url: Some("https://example.com/stale-hard".into()),
                    ..Default::default()
                },
            })
            .unwrap()
            .tab
            .expect("work tab");
        world.pump();
        let old_profile = world.app.engine_profile(&work).expect("work loaded");
        let old_tab = world.app.engine_tab(&tab).expect("work tab materialized");
        let other_work_tabs: Vec<TabId> = world
            .app
            .store()
            .snapshot()
            .tabs
            .values()
            .filter(|listed| listed.profile_id == work && listed.id != tab)
            .map(|listed| listed.id.clone())
            .collect();
        for other in &other_work_tabs {
            if let Some(engine_tab) = world.app.engine_tab(other) {
                world.app.unbind_tab(other);
                let _ = world.engine.close_now(engine_tab);
            }
        }
        world.engine.close_now(old_tab).unwrap();
        assert_eq!(
            world.engine.unload_idle_profile(old_profile),
            Ok("released".into())
        );
        assert_eq!(world.app.engine_tab(&tab), Some(old_tab));

        world.app.reload(tab.clone(), true);
        world.pump();

        let replacement = world
            .app
            .engine_tab(&tab)
            .expect("replacement tab bound after stale profile recovery");
        assert_ne!(replacement, old_tab);
        assert!(
            world
                .engine
                .calls()
                .contains(&MockCall::Tab(replacement, TabCommand::ReloadIgnoringCache)),
            "hard reload requested before TabWillClose must fire on the replacement tab"
        );
    }

    #[test]
    fn live_hard_reload_before_tab_inserted_does_not_fire_twice() {
        use ardia_engine::mock::MockCall;
        use ardia_ui::UiHost;
        let world = World::new(1);
        let tab = world.front.clone();
        let old = world.app.engine_tab(&tab).expect("front materialized");
        world.app.unbind_tab(&tab);
        let _ = world.engine.close_now(old);
        world.engine.defer_tab_opens(true);

        world.app.reload(tab.clone(), true);
        world.pump();
        let opening = world.app.engine_tab(&tab).expect("provisional tab bound");
        assert!(world.app.bridge.lock().hard_reload_on_bind.contains(&tab));

        world.engine.finish_tab_open(opening);
        world.app.reload(tab.clone(), true);
        assert!(!world.app.bridge.lock().hard_reload_on_bind.contains(&tab));

        world.pump();

        let hard_reloads = world
            .engine
            .calls()
            .into_iter()
            .filter(|call| *call == MockCall::Tab(opening, TabCommand::ReloadIgnoringCache))
            .count();
        assert_eq!(
            hard_reloads, 1,
            "TabInserted must not re-fire a hard reload after an immediate live hard reload succeeded"
        );
    }
}
