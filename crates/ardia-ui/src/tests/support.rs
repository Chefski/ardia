use std::sync::Arc;

use ardia_state::windows::WindowKind;
use ardia_state::{Action, BrowserState, NewTab, TabId, WindowId};
use gpui::{Bounds, Pixels, TestAppContext, VisualTestContext, WindowHandle};

use crate::mock::MockUiHost;
use crate::window::browser_window::BrowserWindowView;
use crate::{OpenWindowTarget, UiHost, bind_global_keybindings, open_browser_window};

pub fn chord(keys: &str) -> String {
    chord_on(ardia_state::shortcuts::Platform::current(), keys)
}

pub fn chord_on(platform: ardia_state::shortcuts::Platform, keys: &str) -> String {
    if platform.is_mac() {
        return keys.to_owned();
    }
    keys.split(' ')
        .map(|stroke| {
            if stroke.contains("cmd-") {
                stroke.replace("ctrl-", "super-").replace("cmd-", "ctrl-")
            } else {
                stroke.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn mac_chords_press_the_keys_their_shortcuts_bind_on_windows_and_linux() {
    use ardia_state::shortcuts::Platform;
    assert_eq!(chord_on(Platform::Mac, "cmd-t ctrl-tab"), "cmd-t ctrl-tab");
    for platform in [Platform::Windows, Platform::Linux] {
        assert_eq!(chord_on(platform, "cmd-t"), "ctrl-t");
        assert_eq!(
            chord_on(platform, "ctrl-cmd-m shift-cmd-["),
            "super-ctrl-m shift-ctrl-["
        );
        assert_eq!(
            chord_on(platform, "ctrl-backspace escape"),
            "ctrl-backspace escape"
        );
        assert_eq!(chord_on(platform, "cmd--"), "ctrl--");
    }
}

pub trait MacGlass {
    fn composite_mac_glass(&mut self, composites: bool);
}

impl MacGlass for VisualTestContext {
    fn composite_mac_glass(&mut self, composites: bool) {
        self.set_composites_liquid_glass(composites);
        self.update(|window, _| {
            window.set_background_appearance(if composites {
                gpui::WindowBackgroundAppearance::LiquidGlass
            } else {
                crate::window::chrome_background()
            });
        });
    }
}

pub const CLICK_REACH: std::time::Duration = std::time::Duration::from_millis(200);

pub struct Browser {
    pub host: Arc<MockUiHost>,
    pub window: WindowId,
    pub handle: WindowHandle<BrowserWindowView>,
}

impl Browser {
    pub fn open(cx: &mut TestAppContext) -> Browser {
        Self::open_with(cx, |_| {})
    }

    pub fn open_with(cx: &mut TestAppContext, prepare: impl FnOnce(&MockUiHost)) -> Browser {
        Self::open_kind(cx, WindowKind::Main, prepare)
    }

    pub fn open_kind(
        cx: &mut TestAppContext,
        kind: WindowKind,
        prepare: impl FnOnce(&MockUiHost),
    ) -> Browser {
        cx.update(bind_global_keybindings);
        let host = MockUiHost::fresh();
        let window = host
            .open_window(kind, Some("https://example.com/docs/start"))
            .expect("a window");
        prepare(&host);
        Self::show(cx, host, window)
    }

    #[cfg(target_os = "macos")]
    pub fn reopened(self, cx: &mut TestAppContext) -> Browser {
        let doc = match self.state().to_session_value() {
            serde_json::Value::Object(doc) => doc,
            other => panic!("the saved session is not an object: {other}"),
        };
        let (data, dropped) = ardia_state::persistence::session::session_from_doc(
            doc,
            ardia_state::persistence::session::LoadOptions::default(),
        );
        assert_eq!(dropped, 0, "the saved session dropped rows on reopening");
        self.handle
            .update(cx, |_, window, _| window.remove_window())
            .expect("the window is open");
        cx.run_until_parked();
        cx.update(bind_global_keybindings);
        let restored = BrowserState::from_session(data, ardia_state::store::now_ms());
        assert!(
            restored.window(self.window.as_str()).is_some(),
            "the window comes back"
        );
        let host = MockUiHost::new(Arc::new(ardia_state::BrowserStore::in_memory(
            restored,
            ardia_state::ids::IdGen::with_launch("reopened"),
        )));
        Self::show(cx, host, self.window)
    }

    fn show(cx: &mut TestAppContext, host: Arc<MockUiHost>, window: WindowId) -> Browser {
        let shared: Arc<dyn UiHost> = host.clone();
        let handle = cx
            .update(|cx| {
                open_browser_window(
                    shared,
                    OpenWindowTarget {
                        window_id: window.clone(),
                        ..OpenWindowTarget::default()
                    },
                    cx,
                )
            })
            .expect("the window opens")
            .downcast::<BrowserWindowView>()
            .expect("a browser window");
        handle
            .update(cx, |_, window, _| window.activate_window())
            .expect("the window is open");
        cx.run_until_parked();
        Browser {
            host,
            window,
            handle,
        }
    }

    pub fn state(&self) -> Arc<BrowserState> {
        self.host.store().snapshot()
    }

    pub fn act(&self, cx: &mut TestAppContext, action: Action) {
        self.host.dispatch(action);
        cx.run_until_parked();
    }

    pub fn new_tab(&self, cx: &mut TestAppContext, url: &str) -> TabId {
        let outcome = self
            .host
            .store()
            .dispatch(Action::NewTab {
                window: self.window.clone(),
                tab: NewTab {
                    url: Some(url.to_owned()),
                    ..NewTab::default()
                },
            })
            .expect("a new tab");
        cx.run_until_parked();
        outcome.tab.expect("a tab id")
    }

    pub fn active(&self) -> TabId {
        self.state()
            .active_tab(self.window.as_str())
            .map(|t| t.id.clone())
            .expect("an active tab")
    }

    pub fn tab_count(&self) -> usize {
        self.state().view_tabs(self.window.as_str(), None).len()
    }

    pub fn keys(&self, cx: &mut TestAppContext, keys: &str) {
        cx.simulate_keystrokes(self.handle.into(), &chord(keys));
        cx.run_until_parked();
    }

    pub fn typed(&self, cx: &mut TestAppContext, text: &str) {
        cx.simulate_input(self.handle.into(), text);
        cx.run_until_parked();
    }

    pub fn view<R>(
        &self,
        cx: &mut TestAppContext,
        read: impl FnOnce(&BrowserWindowView) -> R,
    ) -> R {
        self.handle
            .read_with(cx, |view, _| read(view))
            .expect("the window is open")
    }

    pub fn bounds(
        &self,
        cx: &mut TestAppContext,
        selector: &'static str,
    ) -> Option<Bounds<Pixels>> {
        let mut visual = VisualTestContext::from_window(self.handle.into(), cx);
        visual.run_until_parked();
        visual.debug_bounds(selector)
    }

    pub fn open_peek_fully(&self, cx: &mut TestAppContext) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while self.view(cx, |view| view.peek_motion.motion().phase())
            != crate::content::peek_motion::PeekPhase::Open
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(8));
            self.handle
                .update(cx, |_, window, _| window.refresh())
                .expect("open");
            self.bounds(cx, "peek-overlay");
        }
    }

    pub fn settle_rows(&self, cx: &mut TestAppContext) {
        let frame = std::time::Duration::from_millis(16);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let window = self.window.as_str().to_owned();
        let mut last = self.bounds(cx, "new-tab-row");
        let mut still = 0;
        while still < 2 {
            assert!(
                std::time::Instant::now() < deadline,
                "the sidebar rows never came to rest"
            );
            if crate::sidebar::motion_clock::stepped() {
                crate::sidebar::motion_clock::advance(frame);
            } else {
                std::thread::sleep(frame);
            }
            self.handle
                .update(cx, |_, window, _| window.refresh())
                .expect("open");
            let now = self.bounds(cx, "new-tab-row");
            let moving = crate::sidebar::list_motion::in_motion(&window)
                || crate::sidebar::drag_motion::busy(&window)
                || crate::sidebar::pager::paging(&window);
            still = if now == last && !moving { still + 1 } else { 0 };
            last = now;
        }
    }

    pub fn settle_peek(&self, cx: &mut TestAppContext) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while self.bounds(cx, "peek-overlay").is_some() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(8));
            self.handle
                .update(cx, |_, window, _| window.refresh())
                .expect("open");
        }
    }

    pub fn click(&self, cx: &mut TestAppContext, selector: &'static str) {
        cx.executor().advance_clock(CLICK_REACH);
        self.redraw(cx);
        let bounds = self
            .bounds(cx, selector)
            .unwrap_or_else(|| panic!("{selector} is on screen"));
        let mut visual = VisualTestContext::from_window(self.handle.into(), cx);
        visual.simulate_click(bounds.center(), gpui::Modifiers::none());
        visual.run_until_parked();
    }

    pub fn hold_makes(&self, cx: &mut TestAppContext, value: &str) {
        self.act(
            cx,
            Action::UpdateSettings {
                patch: ardia_state::settings::SettingsPatch::new().set("tabHold", value),
                from_sync: false,
            },
        );
        self.redraw(cx);
    }

    pub fn redraw(&self, cx: &mut TestAppContext) {
        self.handle
            .update(cx, |_, window, cx| {
                window.refresh();
                cx.notify();
            })
            .expect("the window is open");
        cx.run_until_parked();
    }
}

pub fn tab_row_selector(tab: &TabId) -> &'static str {
    Box::leak(format!("tab-row:{tab}").into_boxed_str())
}

pub fn tab_row(browser: &Browser, cx: &mut TestAppContext, tab: &TabId) -> Bounds<Pixels> {
    browser
        .bounds(cx, tab_row_selector(tab))
        .unwrap_or_else(|| panic!("row {tab:?} is on screen"))
}

pub fn creep(visual: &mut VisualTestContext, from: gpui::Point<Pixels>, to: gpui::Point<Pixels>) {
    let steps = (f32::from((to.y - from.y).abs()) / 2.0).ceil().max(1.0) as usize;
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let at = gpui::point(from.x, from.y + (to.y - from.y) * t);
        visual.simulate_mouse_move(at, gpui::MouseButton::Left, gpui::Modifiers::none());
        visual.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(8));
    }
}

pub fn release(visual: &mut VisualTestContext, at: gpui::Point<Pixels>) {
    visual.simulate_mouse_up(at, gpui::MouseButton::Left, gpui::Modifiers::none());
    visual.run_until_parked();
}

struct OtherWindow;

impl gpui::Render for OtherWindow {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div()
    }
}

pub fn other_window(cx: &mut TestAppContext) -> gpui::AnyWindowHandle {
    cx.add_window(|_, _| OtherWindow).into()
}

pub fn activate(cx: &mut TestAppContext, window: gpui::AnyWindowHandle) {
    cx.update(|cx| {
        window
            .update(cx, |_, window, _| window.activate_window())
            .expect("the window is open")
    });
    cx.run_until_parked();
}

pub fn bring_forward(cx: &mut TestAppContext, window: gpui::AnyWindowHandle) -> bool {
    let alive = cx.update(|cx| crate::bring_forward_utility(window, true, cx));
    cx.run_until_parked();
    alive
}
