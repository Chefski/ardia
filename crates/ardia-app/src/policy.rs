use std::sync::Weak;

use ardia_engine::{
    ArmedPanel, DefaultPolicy, EngineProfileId, EngineTabId, EngineWindowId, FileChooserAsk,
    FilePanelAsk, HostPolicy, KeyChord, NewBrowserKind, NewBrowserWindow,
};
use ardia_state::WindowId;
use ardia_state::windows::WindowKind;

use crate::coordinator::AppCoordinator;
use crate::maps::ProfileOwner;

pub use ardia_ui::keybindings::MENU_RESERVED as RESERVED_COMMANDS;

pub struct AppPolicy {
    coordinator: Weak<AppCoordinator>,
    keys: DefaultPolicy,
    page_full_screen_keys: DefaultPolicy,
}

pub fn page_full_screen_chords() -> Vec<KeyChord> {
    use ardia_engine::Modifiers;
    vec![
        KeyChord::new("q", Modifiers::COMMAND),
        KeyChord::new("f", Modifiers::COMMAND | Modifiers::CONTROL),
        KeyChord::new("f", Modifiers::FUNCTION),
    ]
}

impl std::fmt::Debug for AppPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppPolicy")
            .field("reserved", &self.keys.reserved_shortcut_count())
            .finish()
    }
}

impl AppPolicy {
    pub fn new(
        coordinator: Weak<AppCoordinator>,
        reserved: impl IntoIterator<Item = KeyChord>,
    ) -> Self {
        let keys = DefaultPolicy::new();
        keys.set_reserved_shortcuts(reserved);
        let page_full_screen_keys = DefaultPolicy::new();
        page_full_screen_keys.set_reserved_shortcuts(page_full_screen_chords());
        Self {
            coordinator,
            keys,
            page_full_screen_keys,
        }
    }
}

impl HostPolicy for AppPolicy {
    fn new_browser_window(
        &self,
        profile: Option<EngineProfileId>,
        kind: NewBrowserKind,
    ) -> NewBrowserWindow {
        match kind {
            NewBrowserKind::Popup => self
                .coordinator
                .upgrade()
                .filter(|coordinator| coordinator.popups_open_as_tabs())
                .and_then(|coordinator| coordinator.window_for_new_tabs(profile))
                .map_or(NewBrowserWindow::Create, NewBrowserWindow::Use),
            NewBrowserKind::Normal => self
                .coordinator
                .upgrade()
                .and_then(|coordinator| coordinator.window_for_new_tabs(profile))
                .map_or(NewBrowserWindow::Create, NewBrowserWindow::Use),
            NewBrowserKind::App | NewBrowserKind::Devtools | NewBrowserKind::Other => {
                NewBrowserWindow::Refuse
            }
        }
    }

    fn is_reserved_key(&self, chord: &KeyChord) -> bool {
        let page_full_screen = self
            .coordinator
            .upgrade()
            .is_some_and(|coordinator| coordinator.focused_page_full_screen());
        if page_full_screen {
            self.page_full_screen_keys.is_reserved_key(chord)
        } else {
            self.keys.is_reserved_key(chord)
        }
    }

    fn pre_handle_key(&self, window: EngineWindowId, event: &ardia_engine::KeyEvent) -> bool {
        self.coordinator
            .upgrade()
            .is_some_and(|coordinator| coordinator.take_linux_page_shortcut(window, event))
    }

    fn handle_key(&self, window: EngineWindowId, event: &ardia_engine::KeyEvent) -> bool {
        if !is_unmodified_escape(event) {
            return false;
        }
        self.coordinator
            .upgrade()
            .is_some_and(|coordinator| coordinator.handle_unclaimed_escape(window))
    }

    fn window_should_close(&self, window: EngineWindowId) -> bool {
        if let Some(coordinator) = self.coordinator.upgrade() {
            crate::little_handoff::engine_close_asked(&coordinator, window);
            coordinator.engine_window_closing(window);
        }
        true
    }

    fn menu_item_enabled(&self, command: &str, arg: Option<&str>) -> bool {
        self.coordinator
            .upgrade()
            .is_none_or(|coordinator| coordinator.command_enabled(command, arg))
    }

    fn armed_file_panel(&self, window: EngineWindowId, ask: &FilePanelAsk) -> ArmedPanel {
        self.coordinator
            .upgrade()
            .map_or(ArmedPanel::NotArmed, |coordinator| {
                coordinator.answer_armed_panel(window, ask)
            })
    }

    fn armed_file_chooser(&self, tab: EngineTabId, ask: &FileChooserAsk) -> ArmedPanel {
        self.coordinator
            .upgrade()
            .map_or(ArmedPanel::NotArmed, |coordinator| {
                coordinator.answer_armed_chooser(tab, ask)
            })
    }

    fn holds_terminate(&self) -> bool {
        self.coordinator
            .upgrade()
            .is_some_and(|coordinator| coordinator.holds_system_quit())
    }

    fn context_menu_items(
        &self,
        tab: EngineTabId,
        target: &ardia_engine::ContextMenuTarget,
    ) -> Vec<ardia_engine::ContextMenuItem> {
        self.coordinator
            .upgrade()
            .map(|coordinator| coordinator.context_menu_items_for(tab, target))
            .unwrap_or_default()
    }

    fn run_context_menu(
        &self,
        tab: EngineTabId,
        menu: &serde_json::Value,
    ) -> Option<serde_json::Value> {
        if let Some(coordinator) = self.coordinator.upgrade()
            && let Some(state_tab) = coordinator.state_tab(tab)
        {
            coordinator.note_context_menu_point(tab);
            let items = menu
                .get("items")
                .and_then(serde_json::Value::as_array)
                .map_or(0, Vec::len);
            crate::control_events::note_page_menu(
                &coordinator.store().snapshot(),
                &state_tab,
                items,
            );
            let test = std::env::var(crate::control_peer::TEST_ENV).ok();
            let file = crate::menu_test::page_menu_test_file(
                coordinator.config.scratch,
                coordinator.config.data_dir.as_deref(),
                test.as_deref(),
            );
            if let Some((picked, label)) =
                file.and_then(|file| crate::menu_test::page_menu_answer(menu, &file))
            {
                if label == crate::content_blocker::menu_pick::MENU_TITLE {
                    coordinator.post(|me| me.hide_element_menu_picked());
                }
                return Some(picked);
            }
        }
        None
    }
}

fn is_unmodified_escape(event: &ardia_engine::KeyEvent) -> bool {
    if event.kind != ardia_engine::KeyEventKind::Down || event.is_repeat {
        return false;
    }
    let blocked = ardia_engine::Modifiers::COMMAND
        | ardia_engine::Modifiers::OPTION
        | ardia_engine::Modifiers::CONTROL
        | ardia_engine::Modifiers::SHIFT;
    if (event.modifiers.0 & blocked.0) != 0 {
        return false;
    }
    event.key_code == 53 || event.characters_ignoring_modifiers == "\u{1b}"
}

pub fn popups_open_as_tabs_in(enabled: bool, front: Option<WindowKind>) -> bool {
    enabled && front != Some(WindowKind::LittleArdia)
}

impl AppCoordinator {
    pub fn take_linux_page_shortcut(
        &self,
        engine_window: EngineWindowId,
        event: &ardia_engine::KeyEvent,
    ) -> bool {
        if self.backend() != ardia_engine::EngineBackend::Linux || self.focused_page_full_screen() {
            return false;
        }
        let keys = crate::linux_page_keys::keystrokes(event);
        if keys.is_empty() {
            return false;
        }
        let state = self.store().snapshot();
        let Some(command) = ardia_ui::keybindings::reserved_command_for_keys_on(
            ardia_state::shortcuts::Platform::Linux,
            &state,
            &keys,
        ) else {
            return false;
        };
        let Some(window) = self
            .bridge
            .try_lock()
            .and_then(|bridge| bridge.windows.by_right(&engine_window).cloned())
        else {
            return false;
        };
        if state.window(window.as_str()).is_none() {
            return false;
        }
        ardia_telemetry::counts::count("linux_page_shortcuts_taken");
        self.effect(crate::coordinator::ShellEffect::RunCommand {
            window,
            window_number: None,
            command,
            mouse_flags: None,
        });
        true
    }

    pub fn handle_unclaimed_escape(&self, engine_window: EngineWindowId) -> bool {
        let state_window = {
            let Some(bridge) = self.bridge.try_lock() else {
                return false;
            };
            let Some(window) = bridge.windows.by_right(&engine_window).cloned() else {
                return false;
            };
            window
        };
        self.handle_unclaimed_escape_in_window(state_window)
    }

    pub fn handle_unclaimed_escape_in_window(&self, state_window: ardia_state::WindowId) -> bool {
        let (has_popup, has_gpui) = {
            let Some(bridge) = self.bridge.try_lock() else {
                return false;
            };
            let has_popup = bridge.popups.contains_key(&state_window);
            let has_gpui = bridge.gpui.contains_key(&state_window);
            (has_popup, has_gpui)
        };
        let state = self.store().snapshot();
        let Some(browser) = state.window(state_window.as_str()) else {
            return false;
        };
        if browser.chrome.command_bar.open {
            return false;
        }
        if let Some(token) = self
            .plugin_service()
            .and_then(|service| service.popover_token(&state_window))
        {
            self.post(move |coordinator| {
                if let Some(plugins) = coordinator.plugin_service()
                    && plugins.close_popover_if(&state_window, token)
                {
                    ardia_telemetry::counts::count("plugin_popover_escape_closes");
                }
            });
            return true;
        }
        if has_popup {
            self.post(move |coordinator| coordinator.close_popup(&state_window));
            return true;
        }
        if browser.chrome.popover.is_some() {
            self.post(move |coordinator| {
                coordinator.dispatch_quietly(ardia_state::Action::SetPopover {
                    window: state_window,
                    popover: None,
                });
            });
            return true;
        }
        if let Some(peek) = state.shown_peek(state_window.as_str()) {
            let peek_tab = peek.tab_id.clone();
            if state
                .tab(peek_tab.as_str())
                .is_some_and(|tab| tab.live.fullscreen)
            {
                return false;
            }
            if state
                .tab(peek_tab.as_str())
                .is_some_and(|tab| tab.live.find.open)
            {
                self.post(move |coordinator| {
                    coordinator.close_find_bar(peek_tab);
                });
                return true;
            }
            if has_gpui {
                self.post(move |coordinator| {
                    let _ = coordinator.for_ui(Some(state_window), "closePeek", None);
                });
            } else {
                self.post(move |coordinator| {
                    let _ = coordinator.dispatch_action(ardia_state::Action::ClosePeek {
                        window: state_window,
                    });
                });
            }
            return true;
        }
        if let Some(active) = state.active_tab(state_window.as_str())
            && active.live.find.open
        {
            let tab_id = active.id.clone();
            self.post(move |coordinator| {
                coordinator.close_find_bar(tab_id);
            });
            return true;
        }
        if browser.kind == WindowKind::LittleArdia
            && state.fullscreen_tab(state_window.as_str()).is_none()
            && !browser.is_full_screen()
        {
            self.post(move |coordinator| {
                ardia_telemetry::counts::count("little_ardia_escape_closes");
                ardia_ui::host::UiHost::request_window_close(coordinator, state_window);
            });
            return true;
        }
        false
    }

    fn close_find_bar(&self, tab: ardia_state::TabId) {
        let find = self
            .store()
            .snapshot()
            .tab(tab.as_str())
            .map(|entry| entry.live.find.clone())
            .unwrap_or_default();
        ardia_ui::host::UiHost::stop_finding(self, tab.clone());
        self.dispatch_quietly(ardia_state::Action::SetFind {
            tab,
            find: ardia_state::tabs::FindState {
                open: false,
                count: None,
                active: 0,
                ..find
            },
        });
    }
    pub fn popups_open_as_tabs(&self) -> bool {
        let state = self.store().snapshot();
        let front = state
            .focus_order
            .first()
            .and_then(|id| state.window(id.as_str()))
            .map(|w| w.kind);
        popups_open_as_tabs_in(state.settings.popups_open_as_tabs, front)
    }

    pub fn focused_page_full_screen(&self) -> bool {
        let state = self.store().snapshot();
        state
            .focus_order
            .first()
            .is_some_and(|window| state.fullscreen_tab(window.as_str()).is_some())
    }

    pub fn window_for_new_tabs(&self, profile: Option<EngineProfileId>) -> Option<EngineWindowId> {
        let state = self.store().snapshot();
        let bridge = self.bridge.try_lock()?;
        let owner = match profile {
            Some(profile) => Some(bridge.profiles.owner(profile)?.clone()),
            None => None,
        };
        let window = state
            .focus_order
            .iter()
            .chain(state.window_order.iter())
            .filter_map(|id| state.window(id.as_str()))
            .find(|w| match &owner {
                None => w.kind == WindowKind::Main,
                Some(ProfileOwner::Private(_)) => {
                    w.kind == WindowKind::Incognito
                        && bridge.profiles.engine_of(&w.profile_id) == profile
                }
                Some(ProfileOwner::Regular(owner)) => {
                    w.kind == WindowKind::Main
                        && (&w.profile_id == owner
                            || bridge.profiles.engine_of(&w.profile_id) == profile
                            || (!w.profile_id.is_incognito()
                                && state.profiles.contains_key(owner)
                                && state.profiles.contains_key(&w.profile_id)
                                && crate::reconcile::canonical_profile_folder(
                                    &state,
                                    &w.profile_id,
                                ) == crate::reconcile::canonical_profile_folder(&state, owner))
                            || !state.view_tabs(w.id.as_str(), Some(owner)).is_empty())
                }
            })?;
        bridge.windows.by_left(&window.id).copied()
    }

    pub fn engine_window_closing(&self, window: EngineWindowId) {
        match self.bridge.try_lock() {
            Some(mut bridge) => {
                if bridge.windows.by_right(&window).is_some() {
                    bridge
                        .closing_windows
                        .insert(window, crate::counted::token());
                }
            }
            None => log::warn!("{window} closed while its state was busy"),
        }
    }

    pub fn command_enabled(&self, command: &str, arg: Option<&str>) -> bool {
        let state = self.store().snapshot();
        let window = self.command_window(&state);
        let marks = self.menu_marks(&state);
        self.command_enabled_in(&state, window.as_ref(), &marks, command, arg)
    }

    pub(crate) fn command_enabled_in(
        &self,
        state: &ardia_state::BrowserState,
        window: Option<&WindowId>,
        marks: &crate::menu_marks::MenuMarks,
        command: &str,
        arg: Option<&str>,
    ) -> bool {
        let peek = window
            .and_then(|w| state.shown_peek(w.as_str()))
            .and_then(|card| state.tab(card.tab_id.as_str()))
            .filter(|_| {
                ardia_state::commands::Command::from_key(command).is_some_and(|c| c.acts_on_peek())
            });
        let tab = peek.or_else(|| window.and_then(|w| state.active_tab(w.as_str())));
        if crate::app_commands::is_settings_menu_command(command, arg) && self.settings_is_key() {
            return true;
        }
        if marks.is_disabled(command, arg) {
            return false;
        }
        match command {
            "noop" => false,
            "addFolderToSidebar" | "restoreArcFolders" => window
                .and_then(|id| state.window(id.as_str()))
                .is_some_and(|window| window.kind.shows_sidebar()),
            "togglePin" if arg == Some("tile") => {
                tab.is_some_and(|t| t.pin.as_ref().is_some_and(|pin| !pin.is_tile()))
            }
            "reopenClosedTab" => state.newest_closed(window).is_some(),
            "reopenClosedWindow" => {
                crate::menu_bridge::newest_closed_window_in(state, window).is_some()
            }
            "clearRecentlyClosed" => {
                !ardia_state::closed::recently_closed_to_clear(state, window).is_empty()
            }
            "closeTab" | "duplicateTab" | "togglePin" | "togglePinnedRow" | "reload"
            | "forceReload" | "stop" | "copyUrl" | "copyUrlAsMarkdown" | "share" | "toggleMute"
            | "findInPage" | "zoomIn" | "zoomOut" | "zoomReset" | "devTools" | "toggleDevTools"
            | "viewSource" | "print" | "savePage" => tab.is_some(),
            "capture" | "captureVisiblePage" | "captureFullPage" => tab.is_some_and(|t| {
                crate::capture::captures_page(&t.url) && self.engine_tab(&t.id).is_some()
            }),
            "back" => {
                tab.is_some_and(|t| ardia_ui::content::nav_buttons::history_of(state, t, self).back)
            }
            "forward" => tab.is_some_and(|t| t.live.can_go_forward),
            "returnToPinnedUrl" => tab.is_some_and(|t| {
                t.pinned_url.as_deref().is_some_and(|home| {
                    !home.is_empty()
                        && !t.url.is_empty()
                        && !ardia_state::tabs::same_page_key(&t.url, home)
                })
            }),
            "toggleReader" => tab.is_some_and(|t| {
                let reader = self.reader_status_of(&t.id);
                reader.active || reader.available
            }),
            "closeTabGroup" => tab.is_some_and(|t| state.group_of(t.id.as_str()).is_some()),
            "switchProfile" => arg.is_some_and(|profile| state.profile(profile).is_some()),
            "nextProfile" | "previousProfile" => state.profile_order.len() > 1,
            "findNext" | "findPrevious" => tab.is_some_and(|t| !t.live.find.query.is_empty()),
            "togglePageEngine" => tab
                .is_some_and(|t| ardia_state::engines::switchable_engine(&state.settings, &t.url)),
            _ => true,
        }
    }
}

#[cfg(target_os = "macos")]
pub fn reserved_chords(bar: &ardia_engine::macos::menu::MenuBar) -> Vec<KeyChord> {
    bar.commands()
        .into_iter()
        .filter(|item| RESERVED_COMMANDS.contains(&item.command.as_str()))
        .filter_map(|item| {
            let shortcut = item.shortcut.as_ref()?;
            Some(KeyChord::new(
                shortcut.key.clone(),
                ardia_engine::Modifiers(shortcut.modifiers),
            ))
        })
        .collect()
}

#[cfg(all(test, target_os = "macos"))]
mod reserved_tests {
    use super::*;
    use ardia_engine::Modifiers;

    #[test]
    fn a_focused_page_never_takes_the_old_apps_reserved_shortcuts() {
        let bar = ardia_engine::macos::menu::dia_menu_bar(&Default::default());
        let reserved = reserved_chords(&bar);
        for (chord, what) in [
            (KeyChord::new("\u{9}", Modifiers::CONTROL), "⌃Tab"),
            (
                KeyChord::new("\u{9}", Modifiers::CONTROL | Modifiers::SHIFT),
                "⌃⇧Tab",
            ),
            (
                KeyChord::new("c", Modifiers::SHIFT | Modifiers::COMMAND),
                "⇧⌘C",
            ),
            (
                KeyChord::new("a", Modifiers::SHIFT | Modifiers::COMMAND),
                "⇧⌘A",
            ),
        ] {
            assert!(
                reserved.contains(&chord),
                "{what} isn't reserved: {reserved:?}"
            );
        }
    }
}

#[cfg(test)]
mod popup_tests {
    use super::*;

    #[test]
    fn pop_ups_open_as_tabs_only_when_chosen_and_never_from_little_ardia() {
        assert!(!popups_open_as_tabs_in(false, Some(WindowKind::Main)));
        assert!(popups_open_as_tabs_in(true, Some(WindowKind::Main)));
        assert!(popups_open_as_tabs_in(true, None));
        assert!(popups_open_as_tabs_in(true, Some(WindowKind::Incognito)));
        assert!(!popups_open_as_tabs_in(true, Some(WindowKind::LittleArdia)));
    }

    #[test]
    fn unclaimed_escape_closes_plugin_popover_before_other_overlays() {
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(ardia_state::BrowserStore::in_memory(
            ardia_state::BrowserState::from_session(
                ardia_state::persistence::session::SessionData::fresh(
                    ardia_state::persistence::session::LoadOptions::default(),
                ),
                1_795_000_000_000,
            ),
            ardia_state::ids::IdGen::with_launch("plugin-esc"),
        ));
        let engine: std::sync::Arc<dyn ardia_engine::BrowserEngine> =
            std::sync::Arc::new(ardia_engine::MockBrowserEngine::started());
        let app = AppCoordinator::new(store, engine, crate::CoordinatorConfig::default());
        app.set_waker(|| {});
        app.start();
        for _ in 0..8 {
            if app.pump().rounds == 0 {
                break;
            }
        }
        let service = crate::plugins::PluginService::new(
            crate::plugins::PluginFolders::new(dir.path().to_path_buf(), dir.path().join("config")),
            std::sync::Arc::new(crate::plugins::CoordinatorEnv::new(app.weak())),
        );
        let window = app
            .store()
            .snapshot()
            .window_order
            .first()
            .cloned()
            .expect("window");
        let _ = service.insert_test_popover(window.clone());
        *app.plugins.lock() = Some(service.clone());
        app.dispatch_action(ardia_state::Action::SetPopover {
            window: window.clone(),
            popover: Some(ardia_state::windows::Popover::Downloads),
        })
        .unwrap();
        app.pump();
        let engine_window = app.engine_window(&window).expect("engine window");
        service.with_state_locked(|| {
            assert!(
                ardia_ui::plugins::PluginHost::popover(service.as_ref(), &window).is_some(),
                "GPUI popover read must not block while PluginService::state is held"
            );
            assert!(app.handle_unclaimed_escape(engine_window));
            app.pump();
            assert!(
                service.popover_token(&window).is_none(),
                "unclaimed escape must close the plugin popover without waiting on PluginService::state"
            );
        });
        assert_eq!(
            app.store()
                .snapshot()
                .window(window.as_str())
                .unwrap()
                .chrome
                .popover,
            Some(ardia_state::windows::Popover::Downloads),
            "state popover stays open until the next Escape"
        );

        let first = service.insert_test_popover(window.clone());
        assert!(app.handle_unclaimed_escape(engine_window));
        let replacement = service.insert_test_popover(window.clone());
        assert_ne!(first, replacement);
        app.pump();
        assert_eq!(
            service.popover_token(&window),
            Some(replacement),
            "a stale Escape close must not dismiss a replacement popover"
        );
        service.with_state_locked(|| {
            ardia_ui::plugins::PluginHost::close_popover(service.as_ref(), &window);
            assert!(
                ardia_ui::plugins::PluginHost::popover(service.as_ref(), &window).is_none(),
                "GPUI close_popover must not block while PluginService::state is held"
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn started_app(launch: &str) -> (std::sync::Arc<AppCoordinator>, WindowId) {
        let store = std::sync::Arc::new(ardia_state::BrowserStore::in_memory(
            ardia_state::BrowserState::from_session(
                ardia_state::persistence::session::SessionData::fresh(
                    ardia_state::persistence::session::LoadOptions::default(),
                ),
                1_795_000_000_000,
            ),
            ardia_state::ids::IdGen::with_launch(launch),
        ));
        let engine: std::sync::Arc<dyn ardia_engine::BrowserEngine> =
            std::sync::Arc::new(ardia_engine::MockBrowserEngine::started());
        let app = AppCoordinator::new(store, engine, crate::CoordinatorConfig::default());
        app.set_waker(|| {});
        app.start();
        let window = app
            .store()
            .snapshot()
            .window_order
            .first()
            .cloned()
            .expect("window");
        (app, window)
    }

    fn go_back_enabled(app: &AppCoordinator, window: &WindowId) -> bool {
        app.command_enabled_in(
            &app.store().snapshot(),
            Some(window),
            &crate::menu_marks::MenuMarks::default(),
            "back",
            None,
        )
    }

    #[test]
    fn go_back_is_enabled_when_back_closes_a_shown_or_expanded_peek() {
        let (app, window) = started_app("peek-back-menu");
        let source = app
            .dispatch_action(ardia_state::Action::NewTab {
                window: window.clone(),
                tab: ardia_state::actions::NewTab {
                    url: Some("https://source.example/".into()),
                    ..ardia_state::actions::NewTab::default()
                },
            })
            .unwrap()
            .tab
            .expect("source tab");
        assert!(!go_back_enabled(&app, &window));
        let peek = app
            .dispatch_action(ardia_state::Action::OpenPeek {
                window: window.clone(),
                url: "https://peek.example/article".into(),
                source: Some(source),
            })
            .unwrap()
            .tab
            .expect("peek tab");
        assert!(go_back_enabled(&app, &window));
        app.dispatch_action(ardia_state::Action::PromotePeek {
            window: window.clone(),
        })
        .unwrap();
        let state = app.store().snapshot();
        assert_eq!(
            state.active_tab(window.as_str()).map(|t| t.id.clone()),
            Some(peek.clone())
        );
        assert!(!state.tab(peek.as_str()).expect("expanded").live.can_go_back);
        assert!(go_back_enabled(&app, &window));
    }

    #[test]
    fn return_to_pinned_url_menu_command_uses_alias_aware_same_page() {
        let store = std::sync::Arc::new(ardia_state::BrowserStore::in_memory(
            ardia_state::BrowserState::from_session(
                ardia_state::persistence::session::SessionData::fresh(
                    ardia_state::persistence::session::LoadOptions::default(),
                ),
                1_795_000_000_000,
            ),
            ardia_state::ids::IdGen::with_launch("pin-menu"),
        ));
        let engine: std::sync::Arc<dyn ardia_engine::BrowserEngine> =
            std::sync::Arc::new(ardia_engine::MockBrowserEngine::started());
        let app = AppCoordinator::new(store, engine, crate::CoordinatorConfig::default());
        app.set_waker(|| {});
        app.start();
        let window = app
            .store()
            .snapshot()
            .window_order
            .first()
            .cloned()
            .expect("window");
        let pinned = app
            .dispatch_action(ardia_state::Action::NewTab {
                window: window.clone(),
                tab: ardia_state::actions::NewTab {
                    url: Some("ardia://flags".into()),
                    pin: Some(ardia_state::model::TabPin::TILE),
                    ..ardia_state::actions::NewTab::default()
                },
            })
            .unwrap()
            .tab
            .expect("pinned tab");
        app.dispatch_action(ardia_state::Action::UpdatePage {
            tab: pinned.clone(),
            update: ardia_state::actions::PageUpdate {
                url: Some("chrome://flags/".into()),
                ..ardia_state::actions::PageUpdate::default()
            },
        })
        .unwrap();
        let marks = crate::menu_marks::MenuMarks::default();
        assert!(!app.command_enabled_in(
            &app.store().snapshot(),
            Some(&window),
            &marks,
            "returnToPinnedUrl",
            None,
        ));
        app.dispatch_action(ardia_state::Action::UpdatePage {
            tab: pinned,
            update: ardia_state::actions::PageUpdate {
                url: Some("chrome://settings/cookies".into()),
                ..ardia_state::actions::PageUpdate::default()
            },
        })
        .unwrap();
        assert!(app.command_enabled_in(
            &app.store().snapshot(),
            Some(&window),
            &marks,
            "returnToPinnedUrl",
            None,
        ));
    }
}
