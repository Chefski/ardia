use std::sync::Arc;

use ardia_state::windows::WindowKind;
use gpui::{Modifiers, TestAppContext, VisualTestContext, WindowHandle, px};

use crate::import::{ImportWindowView, Stage};
use crate::little_ardia::LittleArdiaWindowView;
use crate::mock::{HostCall, MockUiHost};
use crate::onboarding::OnboardingWindowView;
use crate::settings::SettingsWindowView;
use crate::settings::rows::Pane;
use crate::{
    OpenWindowTarget, UiHost, bind_global_keybindings, open_import_window,
    open_little_ardia_window, open_onboarding_window, open_settings_window,
};

fn host(cx: &mut TestAppContext) -> Arc<MockUiHost> {
    cx.update(bind_global_keybindings);
    let host = MockUiHost::fresh();
    host.open_window(WindowKind::Main, Some("https://example.com"))
        .expect("a main window");
    host
}

fn click(cx: &mut TestAppContext, window: gpui::AnyWindowHandle, selector: &'static str) {
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.run_until_parked();
    let bounds = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is on screen"));
    visual.simulate_click(bounds.center(), Modifiers::none());
    visual.run_until_parked();
}

fn bounds(
    cx: &mut TestAppContext,
    window: gpui::AnyWindowHandle,
    selector: &'static str,
) -> Option<gpui::Bounds<gpui::Pixels>> {
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.run_until_parked();
    visual.debug_bounds(selector)
}

struct SteppedMotionClock;

impl SteppedMotionClock {
    fn enter() -> Self {
        crate::sidebar::motion_clock::step_by_hand();
        Self
    }
}

impl Drop for SteppedMotionClock {
    fn drop(&mut self) {
        crate::sidebar::motion_clock::run_freely();
    }
}

fn settle_onboarding(cx: &mut TestAppContext, handle: WindowHandle<OnboardingWindowView>) {
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    for _ in 0..4 {
        crate::sidebar::motion_clock::advance(std::time::Duration::from_millis(16));
        visual.update(|window, _| window.refresh());
        visual.run_until_parked();
    }
    crate::sidebar::motion_clock::advance(std::time::Duration::from_secs(2));
    for _ in 0..2 {
        visual.update(|window, _| window.refresh());
        visual.run_until_parked();
    }
}

fn settings(cx: &mut TestAppContext) -> (Arc<MockUiHost>, WindowHandle<SettingsWindowView>) {
    let host = host(cx);
    let shared: Arc<dyn UiHost> = host.clone();
    let handle = cx
        .update(|cx| open_settings_window(shared, cx))
        .expect("settings open")
        .downcast::<SettingsWindowView>()
        .expect("a settings window");
    cx.run_until_parked();
    (host, handle)
}

#[gpui::test]
fn the_shortcuts_list_keeps_a_row_found_by_its_press(cx: &mut TestAppContext) {
    use ardia_state::shortcuts::{ShiftLayer, Shortcut};

    let (host, handle) = settings(cx);
    let bind = |id: &str, glyphs: &str| {
        host.store()
            .dispatch(ardia_state::Action::SetShortcut {
                id: id.to_owned(),
                shortcut: Shortcut::parse_glyphs(glyphs),
            })
            .expect("bound");
    };
    let listed = |cx: &mut TestAppContext, query: &str| -> Vec<gpui::SharedString> {
        let query = query.to_owned();
        handle
            .update(cx, |view, _, _| {
                view.shortcut_query = query;
                crate::settings::panes::shortcut_entries(view)
                    .into_iter()
                    .map(|entry| entry.id)
                    .collect()
            })
            .expect("open")
    };
    click(cx, handle.into(), "settings-pane:Shortcuts");
    cx.update(|cx| crate::keybindings::set_shift_layer(ShiftLayer::us(), cx));
    bind("downloads", "⌘{");
    cx.run_until_parked();
    assert!(
        listed(cx, "⇧⌘[").iter().any(|id| id == "downloads"),
        "⇧⌘[ is the press Downloads' ⌘{{ makes on US"
    );
    bind("downloads", "⌘/");
    cx.run_until_parked();
    assert!(
        !listed(cx, "⇧⌘7").iter().any(|id| id == "downloads"),
        "on US ⌘/ isn't the ⇧⌘7 press"
    );
    let norwegian = ShiftLayer::from_keys([('7', '/'), ('0', '='), ('+', '?')]);
    cx.update(|cx| crate::keybindings::set_shift_layer(norwegian, cx));
    cx.run_until_parked();
    assert!(
        listed(cx, "⇧⌘7").iter().any(|id| id == "downloads"),
        "⇧⌘7 is the press Downloads' ⌘/ makes on Norwegian"
    );
    assert!(!listed(cx, "⇧⌘8").iter().any(|id| id == "downloads"));
}

#[gpui::test]
fn settings_key_search_resolves_with_the_active_layout(cx: &mut TestAppContext) {
    use ardia_state::shortcuts::{ShiftLayer, Shortcut};

    let (host, handle) = settings(cx);
    let german = ShiftLayer::from_keys([('+', '*'), ('0', '='), ('7', '/'), ('ß', '?')]);
    cx.update(|cx| crate::keybindings::set_shift_layer(german, cx));
    host.store()
        .dispatch(ardia_state::Action::SetShortcut {
            id: "bookmarkPage".to_owned(),
            shortcut: Shortcut::parse_glyphs("⇧⌘="),
        })
        .expect("bound");
    cx.run_until_parked();
    let hits = |cx: &mut TestAppContext, query: &str| -> Vec<gpui::SharedString> {
        let query = query.to_owned();
        handle
            .update(cx, |view, _, _| {
                view.query = query;
                crate::settings::panes::key_hits(view)
                    .into_iter()
                    .map(|hit| hit.id)
                    .collect()
            })
            .expect("open")
    };
    assert!(
        hits(cx, "⌘+").iter().any(|id| id == "zoomIn"),
        "German + has its own key, so ⇧⌘= elsewhere leaves Zoom In's ⌘+"
    );
    assert!(hits(cx, "⇧⌘=").iter().any(|id| id == "bookmarkPage"));
}

#[gpui::test]
fn settings_lists_two_keys_on_the_same_press_as_conflicting(cx: &mut TestAppContext) {
    use ardia_state::shortcuts::{ShiftLayer, Shortcut};

    let (host, handle) = settings(cx);
    let bind = |id: &str, glyphs: &str| {
        host.store()
            .dispatch(ardia_state::Action::SetShortcut {
                id: id.to_owned(),
                shortcut: Shortcut::parse_glyphs(glyphs),
            })
            .expect("bound");
    };
    let conflicts =
        |cx: &mut TestAppContext, id: &str| -> (Vec<gpui::SharedString>, gpui::SharedString) {
            handle
                .read_with(cx, |view, _| {
                    let entries = crate::settings::panes::shortcut_entries(view);
                    let entry = entries.iter().find(|entry| entry.id == id).expect("listed");
                    (entry.conflicts.clone(), entry.title.clone())
                })
                .expect("open")
        };
    click(cx, handle.into(), "settings-pane:Shortcuts");

    let us = ShiftLayer::us();
    cx.update(|cx| crate::keybindings::set_shift_layer(us, cx));
    bind("downloads", "⌘{");
    bind("searchTabs", "⇧⌘[");
    cx.run_until_parked();
    let (_, search_tabs) = conflicts(cx, "searchTabs");
    let (_, downloads) = conflicts(cx, "downloads");
    assert_eq!(
        conflicts(cx, "downloads").0,
        std::slice::from_ref(&search_tabs),
        "⌘{{ is ⇧⌘[ on US"
    );
    assert_eq!(conflicts(cx, "searchTabs").0, [downloads]);

    bind("downloads", "⌘/");
    bind("searchTabs", "⇧⌘7");
    cx.run_until_parked();
    assert!(
        conflicts(cx, "downloads").0.is_empty(),
        "⌘/ isn't ⇧⌘7 on US"
    );
    let norwegian = ShiftLayer::from_keys([('7', '/'), ('0', '='), ('+', '?')]);
    cx.update(|cx| crate::keybindings::set_shift_layer(norwegian, cx));
    cx.run_until_parked();
    assert_eq!(
        conflicts(cx, "downloads").0,
        [search_tabs],
        "a layout switch refreshes the list: ⌘/ is ⇧⌘7 on Norwegian"
    );
}

#[gpui::test]
fn settings_panes_switch_and_controls_write_to_the_store(cx: &mut TestAppContext) {
    let (host, handle) = settings(cx);
    assert_eq!(
        handle.read_with(cx, |view, _| view.pane()).expect("open"),
        Pane::General
    );
    click(cx, handle.into(), "settings-pane:Appearance");
    assert_eq!(
        handle.read_with(cx, |view, _| view.pane()).expect("open"),
        Pane::Appearance
    );
    assert!(host.store().snapshot().settings.element_outlines);
    click(cx, handle.into(), "toggle:elementOutlines");
    assert!(!host.store().snapshot().settings.element_outlines);
    assert!(!host.store().snapshot().settings.borderless_mode);
    handle
        .update(cx, |view, _, cx| view.reveal("appearance.pageFrame", cx))
        .expect("open");
    let slider = bounds(cx, handle.into(), "slider:pageFrame").expect("a page frame slider");
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.simulate_click(
        gpui::point(slider.left() + px(8.), slider.center().y),
        Modifiers::none(),
    );
    visual.run_until_parked();
    assert!(host.store().snapshot().settings.borderless_mode);
    handle
        .update(cx, |view, _, cx| view.reveal("appearance.theme", cx))
        .expect("open");
    click(cx, handle.into(), "card:appearance.theme:dark");
    assert_eq!(
        host.store().snapshot().settings.appearance,
        ardia_state::settings::Appearance::Dark
    );
    click(cx, handle.into(), "settings-pane:Profiles");
    click(cx, handle.into(), "preset:green");
    let state = host.store().snapshot();
    let profile = state
        .profile(state.profile_order[0].as_str())
        .expect("profile");
    assert_eq!(profile.color.preset(), ardia_theme::ProfileColor::Green);
}

#[gpui::test]
fn tab_layout_shows_the_front_window_and_moves_windows_with_their_own_layout(
    cx: &mut TestAppContext,
) {
    use ardia_state::model::TabLayout;
    let (host, handle) = settings(cx);
    let front = host
        .store()
        .snapshot()
        .main_window_for(None)
        .cloned()
        .expect("a main window");
    host.dispatch(ardia_state::Action::SetTabLayout {
        window: Some(front.clone()),
        layout: TabLayout::Top,
    });
    cx.run_until_parked();
    handle
        .update(cx, |view, _, cx| view.reveal("tabs.layout", cx))
        .expect("open");
    let shown = handle
        .read_with(cx, |view, _| {
            crate::settings::panes::shown_tab_layout(view.state())
        })
        .expect("open");
    assert_eq!(shown, TabLayout::Top);
    click(cx, handle.into(), "card:tabs.layout:sidebar");
    let state = host.store().snapshot();
    assert_eq!(state.settings.tab_layout, TabLayout::Sidebar);
    assert_eq!(state.tab_layout(front.as_str()), TabLayout::Sidebar);
    click(cx, handle.into(), "card:tabs.layout:top");
    let state = host.store().snapshot();
    assert_eq!(state.settings.tab_layout, TabLayout::Top);
    assert_eq!(state.tab_layout(front.as_str()), TabLayout::Top);
}

#[gpui::test]
fn a_focused_private_windows_layout_drives_every_tabs_preview(cx: &mut TestAppContext) {
    use ardia_state::model::TabLayout;
    use ardia_state::windows::WindowKind;
    let (host, handle) = settings(cx);
    let private = host
        .open_window(WindowKind::Incognito, None)
        .expect("a private window");
    host.dispatch(ardia_state::Action::SetTabLayout {
        window: Some(private.clone()),
        layout: TabLayout::Top,
    });
    host.dispatch(ardia_state::Action::FocusWindow { window: private });
    cx.run_until_parked();
    assert_eq!(
        host.store().snapshot().settings.tab_layout,
        TabLayout::Sidebar
    );
    let (shown, side_row, hide_tabs, buttons) = handle
        .read_with(cx, |view, _| {
            let find = |id| crate::settings::rows::find(id).expect("row");
            (
                crate::settings::panes::shown_tab_layout(view.state()),
                find("tabs.sidebarSide").shown_in(&view.state().settings, &view.system),
                crate::settings::panes::description(view, find("tabs.autoHideTabs")),
                crate::settings::panes::description(view, find("tabs.buttons")),
            )
        })
        .expect("open");
    assert_eq!(shown, TabLayout::Top);
    assert!(!side_row);
    assert!(hide_tabs.is_some_and(|text| text.contains("top edge")));
    assert_eq!(buttons.as_deref(), Some("Hide Tabs in the toolbar."));
}

#[gpui::test]
fn settings_popups_pick_a_value_and_close(cx: &mut TestAppContext) {
    let (host, handle) = settings(cx);
    handle
        .update(cx, |view, _, cx| view.reveal("tabs.sleepingTabs", cx))
        .expect("open");
    assert!(bounds(cx, handle.into(), "popup-menu:tabs.sleepingTabs").is_none());
    click(cx, handle.into(), "popup:tabs.sleepingTabs");
    assert!(bounds(cx, handle.into(), "popup-menu:tabs.sleepingTabs").is_some());
    let item = bounds(cx, handle.into(), "popup-menu:tabs.sleepingTabs").expect("menu");
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.simulate_click(
        gpui::point(item.center().x, item.bottom() - px(14.)),
        Modifiers::none(),
    );
    visual.run_until_parked();
    let settings = host.store().snapshot().settings.clone();
    assert!(settings.fade_unloaded_tabs && !settings.strike_sleeping_tabs);
    assert_eq!(crate::settings::panes::sleeping_look(&settings), "fade");
    assert!(bounds(cx, handle.into(), "popup-menu:tabs.sleepingTabs").is_none());
    handle
        .update(cx, |view, _, cx| view.reveal("tabs.buttons", cx))
        .expect("open");
    click(cx, handle.into(), "check:showClearButton");
    assert!(!host.store().snapshot().settings.show_clear_button);
}

#[gpui::test]
fn settings_popups_open_a_native_menu_at_the_pointer_when_one_exists(cx: &mut TestAppContext) {
    let (host, handle) = settings(cx);
    handle
        .update(cx, |view, _, cx| {
            view.reveal("appearance.selectedTabGlow", cx)
        })
        .expect("open");
    host.take_calls();
    host.set_menu_pick(Some(Some("soft".into())));
    click(cx, handle.into(), "popup:appearance.selectedTabGlow");
    assert!(bounds(cx, handle.into(), "popup-menu:appearance.selectedTabGlow").is_none());
    let menus: Vec<Vec<(String, String, bool)>> = host
        .take_calls()
        .into_iter()
        .filter_map(|call| match call {
            HostCall::ShowMenu(items) => Some(
                items
                    .into_iter()
                    .map(|item| (item.id, item.title, item.checked))
                    .collect(),
            ),
            _ => None,
        })
        .collect();
    assert_eq!(
        menus,
        vec![vec![
            ("full".to_owned(), "Full".to_owned(), true),
            ("soft".to_owned(), "Soft".to_owned(), false),
            ("off".to_owned(), "Off".to_owned(), false),
        ]]
    );
    assert_eq!(
        host.store().snapshot().settings.selected_tab_glow,
        ardia_state::settings::SelectedTabGlowSetting::Soft
    );
    host.set_menu_pick(Some(Some("soft".into())));
    click(cx, handle.into(), "popup:appearance.selectedTabGlow");
    assert_eq!(
        host.store().snapshot().settings.selected_tab_glow,
        ardia_state::settings::SelectedTabGlowSetting::Soft
    );
}

#[gpui::test]
fn settings_back_and_forward_walk_the_visited_panes(cx: &mut TestAppContext) {
    let (_, handle) = settings(cx);
    let pane = |cx: &mut TestAppContext| handle.read_with(cx, |view, _| view.pane()).expect("open");
    assert!(
        handle
            .read_with(cx, |view, _| !view.can_go_back())
            .expect("open")
    );
    click(cx, handle.into(), "settings-pane:Tabs");
    click(cx, handle.into(), "settings-pane:Advanced");
    click(cx, handle.into(), "settings-back");
    assert_eq!(pane(cx), Pane::Tabs);
    click(cx, handle.into(), "settings-back");
    assert_eq!(pane(cx), Pane::General);
    click(cx, handle.into(), "settings-forward");
    assert_eq!(pane(cx), Pane::Tabs);
    click(cx, handle.into(), "settings-pane:Shortcuts");
    assert!(
        handle
            .read_with(cx, |view, _| !view.can_go_forward())
            .expect("open")
    );
}

#[gpui::test]
fn settings_back_and_forward_return_each_pane_to_where_it_was_scrolled(cx: &mut TestAppContext) {
    let (_, handle) = settings(cx);
    let scrolled_to = |cx: &mut TestAppContext, y: f32| {
        handle
            .update(cx, |view, window, _| {
                view.scroll
                    .set_offset(gpui::point(gpui::px(0.), gpui::px(-y)));
                window.refresh();
            })
            .expect("open");
        cx.run_until_parked();
    };
    let offset = |cx: &mut TestAppContext| {
        handle
            .read_with(cx, |view, _| view.scroll.offset().y)
            .expect("open")
    };
    click(cx, handle.into(), "settings-pane:Tabs");
    scrolled_to(cx, 240.);
    let tabs_offset = offset(cx);
    assert!(tabs_offset < gpui::px(0.), "the Tabs pane scrolls");
    click(cx, handle.into(), "settings-pane:Advanced");
    assert_eq!(offset(cx), gpui::px(0.), "a new pane opens at the top");
    scrolled_to(cx, 120.);
    let advanced_offset = offset(cx);
    click(cx, handle.into(), "settings-back");
    assert_eq!(offset(cx), tabs_offset, "Back lost the Tabs pane's scroll");
    click(cx, handle.into(), "settings-forward");
    assert_eq!(
        offset(cx),
        advanced_offset,
        "Forward lost the Advanced pane's scroll"
    );
}

#[gpui::test]
#[cfg(target_os = "macos")]
fn the_custom_clean_up_sheet_checks_and_saves_its_time(cx: &mut TestAppContext) {
    let (host, handle) = settings(cx);
    handle
        .update(cx, |view, window, cx| view.open_clean_up_sheet(window, cx))
        .expect("open");
    cx.run_until_parked();
    click(cx, handle.into(), "clean-up-amount");
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-a"));
    cx.simulate_input(handle.into(), "0");
    let typed = handle
        .read_with(cx, |view, cx| {
            (
                view.sheet_amount.read(cx).text().to_owned(),
                view.clean_up_sheet,
            )
        })
        .expect("open");
    assert_eq!(typed, ("0".to_owned(), Some(("days", false))));
    click(cx, handle.into(), "clean-up-save");
    let after = handle
        .read_with(cx, |view, _| view.clean_up_sheet)
        .expect("open");
    assert_eq!(after, Some(("days", true)));
    assert!(bounds(cx, handle.into(), "clean-up-invalid").is_some());
    assert!(
        host.store()
            .snapshot()
            .settings
            .clean_up_inactive_tabs_after_minutes
            .is_none()
    );
    click(cx, handle.into(), "clean-up-amount");
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-a"));
    cx.simulate_input(handle.into(), "3");
    click(cx, handle.into(), "clean-up-save");
    assert_eq!(
        host.store()
            .snapshot()
            .settings
            .clean_up_inactive_tabs_after_minutes,
        Some(3.0 * 1440.0)
    );
    assert!(bounds(cx, handle.into(), "clean-up-save").is_none());
}

#[gpui::test]
#[cfg(target_os = "macos")]
fn the_profile_name_field_shows_and_renames_the_profile(cx: &mut TestAppContext) {
    let (host, handle) = settings(cx);
    click(cx, handle.into(), "settings-pane:Profiles");
    let shown = handle
        .read_with(cx, |view, cx| view.profile_name.read(cx).text().to_owned())
        .expect("open");
    let state = host.store().snapshot();
    let profile = state
        .profile(state.profile_order[0].as_str())
        .expect("profile");
    assert_eq!(shown, profile.name);
    click(cx, handle.into(), "profile-name");
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-a"));
    cx.simulate_input(handle.into(), "Work");
    cx.simulate_keystrokes(handle.into(), "enter");
    cx.run_until_parked();
    let state = host.store().snapshot();
    assert_eq!(
        state
            .profile(state.profile_order[0].as_str())
            .expect("profile")
            .name,
        "Work"
    );
}

fn first_profile_name(host: &MockUiHost) -> String {
    let state = host.store().snapshot();
    state
        .profile(state.profile_order[0].as_str())
        .expect("profile")
        .name
        .clone()
}

#[cfg(target_os = "macos")]
fn type_profile_name(
    cx: &mut TestAppContext,
    handle: WindowHandle<SettingsWindowView>,
    name: &str,
) {
    click(cx, handle.into(), "settings-pane:Profiles");
    click(cx, handle.into(), "profile-name");
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-a"));
    cx.simulate_input(handle.into(), name);
    cx.run_until_parked();
}

#[gpui::test]
#[cfg(target_os = "macos")]
fn the_profile_name_saves_when_the_field_loses_focus(cx: &mut TestAppContext) {
    let (host, handle) = settings(cx);
    handle
        .update(cx, |_, window, _| window.activate_window())
        .expect("open");
    type_profile_name(cx, handle, "Work");
    handle
        .update(cx, |view, window, cx| {
            window.focus(&view.focus, cx);
            cx.notify();
        })
        .expect("open");
    VisualTestContext::from_window(handle.into(), cx).run_until_parked();
    assert_eq!(first_profile_name(&host), "Work");
}

#[gpui::test]
#[cfg(target_os = "macos")]
fn closing_settings_keeps_an_unsaved_profile_name(cx: &mut TestAppContext) {
    let (host, handle) = settings(cx);
    type_profile_name(cx, handle, "Home");
    handle
        .update(cx, |_, window, _| window.remove_window())
        .expect("open");
    cx.run_until_parked();
    assert_eq!(first_profile_name(&host), "Home");
}

#[gpui::test]
#[cfg(target_os = "macos")]
fn a_padded_profile_name_is_trimmed_in_the_field_so_a_later_rename_shows(cx: &mut TestAppContext) {
    let (host, handle) = settings(cx);
    type_profile_name(cx, handle, "  Work  ");
    cx.simulate_keystrokes(handle.into(), "enter");
    cx.run_until_parked();
    assert_eq!(first_profile_name(&host), "Work");
    let field = |cx: &mut TestAppContext| {
        handle
            .read_with(cx, |view, cx| view.profile_name.read(cx).text().to_owned())
            .expect("open")
    };
    assert_eq!(field(cx), "Work");
    let profile = host.store().snapshot().profile_order[0].clone();
    host.dispatch(ardia_state::Action::UpdateProfile {
        profile,
        patch: ardia_state::ProfilePatch {
            name: Some("Renamed Elsewhere".into()),
            ..ardia_state::ProfilePatch::default()
        },
    });
    cx.run_until_parked();
    assert_eq!(field(cx), "Renamed Elsewhere");
}

#[gpui::test]
fn the_profile_name_field_never_writes_back_a_stale_name(cx: &mut TestAppContext) {
    let (host, handle) = settings(cx);
    click(cx, handle.into(), "settings-pane:Profiles");
    let profile = host.store().snapshot().profile_order[0].clone();
    host.dispatch(ardia_state::Action::UpdateProfile {
        profile,
        patch: ardia_state::ProfilePatch {
            name: Some("Renamed Elsewhere".into()),
            ..ardia_state::ProfilePatch::default()
        },
    });
    cx.run_until_parked();
    click(cx, handle.into(), "profile-name");
    cx.simulate_keystrokes(handle.into(), "enter");
    cx.run_until_parked();
    assert_eq!(first_profile_name(&host), "Renamed Elsewhere");
    assert_eq!(
        handle
            .read_with(cx, |view, cx| view.profile_name.read(cx).text().to_owned())
            .expect("open"),
        "Renamed Elsewhere"
    );
}

#[gpui::test]
fn automatic_sidebar_text_contrast_follows_increase_contrast(cx: &mut TestAppContext) {
    let (_host, handle) = settings(cx);
    let high = |cx: &mut TestAppContext| {
        handle
            .read_with(cx, |view, _| view.look.high_contrast)
            .expect("open")
    };
    assert!(!high(cx));
    cx.update(|cx| crate::look::set_system_increase_contrast(true, cx));
    cx.run_until_parked();
    assert!(high(cx));
    cx.update(|cx| crate::look::set_system_increase_contrast(false, cx));
    cx.run_until_parked();
    assert!(!high(cx));
}

#[gpui::test]
fn the_download_prompt_toggle_waits_for_its_settings_and_respects_policy(cx: &mut TestAppContext) {
    let (host, handle) = settings(cx);
    let writes = |host: &MockUiHost| {
        host.calls()
            .into_iter()
            .filter(|call| matches!(call, HostCall::SetDownloads { .. }))
            .count()
    };
    handle
        .update(cx, |view, _, cx| view.reveal("general.askWhereToSave", cx))
        .expect("open");
    click(cx, handle.into(), "toggle:askWhereToSave");
    assert_eq!(writes(&host), 0, "nothing is written while settings load");
    let downloads = |managed| crate::host::DownloadSettings {
        folder: "/tmp/downloads".into(),
        ask_where_to_save: false,
        managed,
    };
    host.set_downloads(Some(downloads(true)));
    host.signal().emit(crate::host_data::HostTopics::SYNC);
    click(cx, handle.into(), "toggle:askWhereToSave");
    assert_eq!(writes(&host), 0, "a managed folder can't be changed");
    host.set_downloads(Some(downloads(false)));
    host.signal().emit(crate::host_data::HostTopics::SYNC);
    click(cx, handle.into(), "toggle:askWhereToSave");
    assert_eq!(writes(&host), 1);
}

#[gpui::test]
fn the_recorder_takes_a_middle_click_as_a_mouse_shortcut(cx: &mut TestAppContext) {
    let (host, handle) = settings(cx);
    click(cx, handle.into(), "settings-pane:Shortcuts");
    click(cx, handle.into(), "shortcut:newTab");
    let field = bounds(cx, handle.into(), "shortcut:newTab").expect("field");
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.simulate_event(gpui::MouseDownEvent {
        button: gpui::MouseButton::Middle,
        position: field.center(),
        modifiers: Modifiers::command(),
        click_count: 1,
        first_mouse: false,
    });
    visual.run_until_parked();
    let state = host.store().snapshot();
    assert_eq!(
        state.settings.mouse_shortcuts.get("newTab").cloned(),
        Some(vec!["mouse:middle".to_owned(), "command".to_owned()])
    );
    assert!(bounds(cx, handle.into(), "shortcut-mouse:newTab").is_some());
    assert!(
        handle
            .read_with(cx, |view, _| view.recording().is_none())
            .expect("open")
    );
}

#[gpui::test]
fn settings_search_finds_commands_by_their_keys(cx: &mut TestAppContext) {
    let (_, handle) = settings(cx);
    click(cx, handle.into(), "settings-search");
    cx.simulate_input(handle.into(), "⌘T");
    cx.run_until_parked();
    assert!(bounds(cx, handle.into(), "settings-keys:newTab").is_some());
    cx.simulate_keystrokes(handle.into(), "enter");
    cx.run_until_parked();
    assert_eq!(
        handle.read_with(cx, |view, _| view.pane()).expect("open"),
        Pane::Shortcuts
    );
}

#[gpui::test]
#[cfg(target_os = "macos")]
fn search_by_keys_filters_the_shortcut_list_to_that_combo(cx: &mut TestAppContext) {
    let (_, handle) = settings(cx);
    click(cx, handle.into(), "settings-pane:Shortcuts");
    click(cx, handle.into(), "shortcuts-key-search");
    assert!(
        handle
            .read_with(cx, |view, _| view.key_searching)
            .expect("open")
    );
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-t"));
    cx.run_until_parked();
    assert!(
        handle
            .read_with(cx, |view, _| !view.key_searching)
            .expect("open")
    );
    assert_eq!(
        handle
            .read_with(cx, |view, _| view.shortcut_query.clone())
            .expect("open"),
        "⌘T"
    );
    assert!(bounds(cx, handle.into(), "shortcut:newTab").is_some());
    assert!(bounds(cx, handle.into(), "shortcut:newWindow").is_none());
    click(cx, handle.into(), "shortcuts-key-search");
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-shift-l"));
    cx.run_until_parked();
    assert!(bounds(cx, handle.into(), "shortcut:toggleSidebar").is_some());
    let also = handle
        .read_with(cx, |view, _| {
            crate::settings::panes::shortcut_entries(view)
                .into_iter()
                .find(|entry| entry.id == "toggleSidebar")
                .map(|entry| entry.also)
        })
        .expect("open");
    assert_eq!(also, Some(vec!["⇧⌘L".to_owned(), "⇧⌘F".to_owned()]));
}

#[gpui::test]
#[cfg(target_os = "macos")]
fn the_app_menu_group_lists_show_all_like_the_old_pane(cx: &mut TestAppContext) {
    let (_, handle) = settings(cx);
    click(cx, handle.into(), "settings-pane:Shortcuts");
    let ids: Vec<String> = handle
        .read_with(cx, |view, _| {
            crate::settings::panes::shortcut_entries(view)
                .into_iter()
                .filter(|entry| entry.menu == "Ardia")
                .map(|entry| entry.id.to_string())
                .collect()
        })
        .expect("open");
    let hide = ids
        .iter()
        .position(|id| *id == "std:hide:")
        .expect("Hide Ardia");
    let show = ids
        .iter()
        .position(|id| *id == "std:unhideAllApplications:")
        .expect("Show All");
    let quit = ids
        .iter()
        .position(|id| *id == "std:quit:")
        .expect("Quit Ardia");
    assert!(hide < show && show < quit);
}

#[gpui::test]
#[cfg(target_os = "macos")]
fn settings_search_lists_results_in_the_sidebar_and_reveals_one(cx: &mut TestAppContext) {
    let (_, handle) = settings(cx);
    click(cx, handle.into(), "settings-search");
    cx.simulate_input(handle.into(), "borderless");
    cx.run_until_parked();
    assert!(bounds(cx, handle.into(), "settings-result:appearance.pageFrame").is_some());
    assert!(bounds(cx, handle.into(), "settings-pane:General").is_none());
    cx.simulate_keystrokes(handle.into(), "enter");
    cx.run_until_parked();
    assert_eq!(
        handle.read_with(cx, |view, _| view.pane()).expect("open"),
        Pane::Appearance
    );
    assert_eq!(
        handle
            .read_with(cx, |view, _| view.flashed())
            .expect("open"),
        Some("appearance.pageFrame")
    );
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.run_until_parked();
    assert!(bounds(cx, handle.into(), "settings-pane:General").is_some());
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-f"));
    cx.simulate_input(handle.into(), "zzzz");
    cx.run_until_parked();
    assert!(bounds(cx, handle.into(), "settings-no-results").is_some());
}

#[gpui::test]
fn opening_settings_to_a_pane_drops_the_search_and_counts_it(cx: &mut TestAppContext) {
    let sharing = super::usage_sharing::sharing_on("settings-search-dropped");
    let (_, handle) = settings(cx);
    click(cx, handle.into(), "settings-search");
    cx.simulate_input(handle.into(), "borderless");
    cx.run_until_parked();
    let _ = sharing.taken();
    cx.update(|cx| crate::settings::request_pane(Pane::Shortcuts, cx));
    cx.run_until_parked();
    assert_eq!(
        handle.read_with(cx, |view, _| view.pane()).expect("open"),
        Pane::Shortcuts
    );
    assert!(bounds(cx, handle.into(), "settings-pane:General").is_some());
    assert_eq!(sharing.take_one("settings_searches_dropped"), 1);
    cx.update(|cx| crate::settings::request_pane(Pane::General, cx));
    cx.run_until_parked();
    assert_eq!(sharing.take_one("settings_searches_dropped"), 0);
}

#[gpui::test]
fn settings_brought_forward_after_being_left_drops_the_old_search(cx: &mut TestAppContext) {
    use crate::tests::support::{activate, bring_forward, other_window};
    let (_, handle) = settings(cx);
    let browser = other_window(cx);
    let search = |cx: &mut TestAppContext| {
        handle
            .read_with(cx, |view, cx| view.search_text(cx).to_owned())
            .expect("open")
    };
    let type_search = |cx: &mut TestAppContext, text: &str| {
        click(cx, handle.into(), "settings-search");
        cx.simulate_input(handle.into(), text);
        cx.run_until_parked();
    };
    activate(cx, handle.into());
    type_search(cx, "borderless");

    assert!(bring_forward(cx, handle.into()));
    assert_eq!(
        search(cx),
        "borderless",
        "asking for Settings while it is in front and in use keeps the search"
    );
    assert!(bounds(cx, handle.into(), "settings-pane:General").is_none());

    activate(cx, browser);
    assert!(bring_forward(cx, handle.into()));
    assert_eq!(search(cx), "");
    assert!(bounds(cx, handle.into(), "settings-pane:General").is_some());
    assert_eq!(cx.update(|cx| cx.active_window()), Some(handle.into()));
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-z"));
    cx.run_until_parked();
    assert_eq!(search(cx), "", "undo can't bring a cleared search back");

    type_search(cx, "dark");
    activate(cx, browser);
    activate(cx, handle.into());
    assert!(bring_forward(cx, handle.into()));
    assert_eq!(
        search(cx),
        "",
        "Settings made key again by coming back to Ardia still counts as left"
    );

    type_search(cx, "tab");
    activate(cx, browser);
    activate(cx, handle.into());
    cx.simulate_input(handle.into(), "s");
    cx.run_until_parked();
    assert!(bring_forward(cx, handle.into()));
    assert_eq!(
        search(cx),
        "tabs",
        "typing after coming back puts it in use"
    );

    cx.update(|cx| {
        handle
            .update(cx, |_, window, _| window.remove_window())
            .expect("open")
    });
    cx.run_until_parked();
    assert!(!bring_forward(cx, handle.into()));
}

#[gpui::test]
fn settings_used_again_after_coming_back_keeps_its_search(cx: &mut TestAppContext) {
    use crate::tests::support::{activate, bring_forward, chord, other_window};
    let (_, handle) = settings(cx);
    let browser = other_window(cx);
    let search = |cx: &mut TestAppContext| {
        handle
            .read_with(cx, |view, cx| view.search_text(cx).to_owned())
            .expect("open")
    };
    let leave_and_return = |cx: &mut TestAppContext| {
        activate(cx, browser);
        activate(cx, handle.into());
    };
    activate(cx, handle.into());
    click(cx, handle.into(), "settings-search");
    cx.simulate_input(handle.into(), "dark");
    cx.run_until_parked();
    handle
        .update(cx, |view, _, cx| view.select(Pane::Profiles, cx))
        .expect("open");
    click(cx, handle.into(), "profile-name");

    leave_and_return(cx);
    cx.simulate_input(handle.into(), "x");
    cx.run_until_parked();
    assert!(bring_forward(cx, handle.into()));
    assert_eq!(search(cx), "dark", "typing in another field puts it in use");

    leave_and_return(cx);
    click(cx, handle.into(), "profile-name");
    assert!(bring_forward(cx, handle.into()));
    assert_eq!(search(cx), "dark", "a click puts it in use");

    leave_and_return(cx);
    cx.simulate_keystrokes(handle.into(), &chord("cmd-,"));
    cx.run_until_parked();
    assert!(bring_forward(cx, handle.into()));
    assert_eq!(search(cx), "", "the key that asks for Settings isn't use");
}

#[gpui::test]
fn undo_cannot_bring_back_a_search_cleared_on_reopen(cx: &mut TestAppContext) {
    use crate::tests::support::{activate, bring_forward, chord, other_window};
    let (_, handle) = settings(cx);
    let browser = other_window(cx);
    let texts = |cx: &mut TestAppContext| {
        handle
            .read_with(cx, |view, cx| {
                (
                    view.search_text(cx).to_owned(),
                    view.shortcut_search_text(cx).to_owned(),
                )
            })
            .expect("open")
    };
    activate(cx, handle.into());
    click(cx, handle.into(), "settings-pane:Shortcuts");
    click(cx, handle.into(), "shortcuts-search");
    cx.simulate_input(handle.into(), "tab");
    cx.run_until_parked();
    activate(cx, browser);
    assert!(bring_forward(cx, handle.into()));
    assert_eq!(texts(cx), (String::new(), String::new()));
    cx.simulate_keystrokes(handle.into(), &chord("cmd-z"));
    cx.run_until_parked();
    assert_eq!(texts(cx), (String::new(), String::new()));

    click(cx, handle.into(), "settings-search");
    cx.simulate_input(handle.into(), "dark");
    cx.simulate_keystrokes(handle.into(), &chord("cmd-a"));
    cx.simulate_keystrokes(handle.into(), "backspace");
    cx.run_until_parked();
    assert_eq!(texts(cx), (String::new(), String::new()));
    activate(cx, browser);
    assert!(bring_forward(cx, handle.into()));
    cx.simulate_keystrokes(handle.into(), &chord("cmd-z"));
    cx.run_until_parked();
    assert_eq!(
        texts(cx),
        (String::new(), String::new()),
        "a search emptied by hand before leaving stays empty"
    );
}

#[gpui::test]
fn a_switch_flipped_mid_search_keeps_the_search_until_settings_is_left_and_reopened(
    cx: &mut TestAppContext,
) {
    use crate::tests::support::{activate, bring_forward, other_window};
    let sharing = super::usage_sharing::sharing_on("settings-reopen-clears-search");
    let (host, handle) = settings(cx);
    let browser = other_window(cx);
    activate(cx, handle.into());
    click(cx, handle.into(), "settings-pane:Shortcuts");
    click(cx, handle.into(), "shortcuts-search");
    cx.simulate_input(handle.into(), "tab");
    click(cx, handle.into(), "settings-search");
    cx.simulate_input(handle.into(), "outlines");
    cx.run_until_parked();
    click(
        cx,
        handle.into(),
        "settings-result:appearance.elementOutlines",
    );
    assert!(host.store().snapshot().settings.element_outlines);
    click(cx, handle.into(), "toggle:elementOutlines");
    assert!(!host.store().snapshot().settings.element_outlines);
    let texts = |cx: &mut TestAppContext| {
        handle
            .read_with(cx, |view, cx| {
                (
                    view.search_text(cx).to_owned(),
                    view.shortcut_search_text(cx).to_owned(),
                )
            })
            .expect("open")
    };
    assert_eq!(texts(cx), ("outlines".to_owned(), "tab".to_owned()));
    assert!(bounds(cx, handle.into(), "settings-pane:General").is_none());
    let _ = sharing.taken();
    assert!(bring_forward(cx, handle.into()));
    assert_eq!(texts(cx), ("outlines".to_owned(), "tab".to_owned()));
    assert_eq!(sharing.take_one("settings_reopens_cleared_search"), 0);

    activate(cx, browser);
    assert!(bring_forward(cx, handle.into()));
    assert_eq!(texts(cx), (String::new(), String::new()));
    assert!(bounds(cx, handle.into(), "settings-pane:General").is_some());
    assert_eq!(sharing.take_one("settings_reopens_cleared_search"), 1);
    activate(cx, browser);
    assert!(bring_forward(cx, handle.into()));
    assert_eq!(sharing.take_one("settings_reopens_cleared_search"), 0);
}

#[gpui::test]
fn the_general_pane_counts_each_time_it_shows_an_unanswering_blocker(cx: &mut TestAppContext) {
    let sharing = super::usage_sharing::sharing_on("content-blocker-unavailable");
    let (host, handle) = settings(cx);
    host.set_content_blocker(Some(crate::site::model::ContentBlockerView::default()));
    click(cx, handle.into(), "settings-pane:Tabs");
    let _ = sharing.taken();
    click(cx, handle.into(), "settings-pane:General");
    handle
        .update(cx, |_, window, _| window.refresh())
        .expect("open");
    cx.run_until_parked();
    assert_eq!(sharing.take_one("content_blocker_unavailable"), 1);
    click(cx, handle.into(), "settings-pane:Tabs");
    click(cx, handle.into(), "settings-pane:General");
    assert_eq!(sharing.take_one("content_blocker_unavailable"), 1);
    host.set_content_blocker(Some(crate::site::model::ContentBlockerView {
        lists: vec![crate::site::model::BlockerList::default()],
        stats: crate::site::model::BlockerStats {
            ready: true,
            ..Default::default()
        },
        ..Default::default()
    }));
    click(cx, handle.into(), "settings-pane:Tabs");
    click(cx, handle.into(), "settings-pane:General");
    assert_eq!(sharing.take_one("content_blocker_unavailable"), 0);
}

#[gpui::test]
fn the_shortcut_recorder_rebinds_a_command(cx: &mut TestAppContext) {
    let (host, handle) = settings(cx);
    click(cx, handle.into(), "settings-pane:Shortcuts");
    click(cx, handle.into(), "shortcut:newTab");
    assert_eq!(
        handle
            .read_with(cx, |view, _| view.recording().map(|s| s.to_string()))
            .expect("open")
            .as_deref(),
        Some("newTab")
    );
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-shift-y"));
    cx.run_until_parked();
    let state = host.store().snapshot();
    let map = state.shortcut_map(ardia_state::shortcuts::Platform::current());
    assert_eq!(
        map.primary("newTab").copied(),
        ardia_state::shortcuts::Shortcut::parse_glyphs("⇧⌘Y")
    );
    assert!(
        handle
            .read_with(cx, |view, _| view.recording().is_none())
            .expect("open")
    );
}

#[gpui::test]
fn little_ardia_shows_its_page_and_promotes_to_the_main_window(cx: &mut TestAppContext) {
    let host = host(cx);
    let little = host
        .open_window(WindowKind::LittleArdia, Some("https://news.example"))
        .expect("a little window");
    let shared: Arc<dyn UiHost> = host.clone();
    let handle = cx
        .update(|cx| {
            open_little_ardia_window(
                shared,
                OpenWindowTarget {
                    window_id: little.clone(),
                    ..OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("little ardia opens")
        .downcast::<LittleArdiaWindowView>()
        .expect("a little ardia window");
    cx.run_until_parked();
    assert_eq!(
        bounds(cx, handle.into(), "little-ardia-bar").map(|b| b.size.height),
        Some(px(38.))
    );
    let card = bounds(cx, handle.into(), "little-ardia-card").expect("a card");
    assert_eq!(card.origin.y, px(38.));
    click(cx, handle.into(), "little-ardia-address");
    assert!(
        handle
            .read_with(cx, |view, _| view.panel().is_open())
            .expect("open")
    );
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.run_until_parked();
    assert!(
        !handle
            .read_with(cx, |view, _| view.panel().is_open())
            .expect("open")
    );
    click(cx, handle.into(), "little-open");
    assert!(host.calls().contains(&HostCall::LittleToMain(little)));
}

struct SwitchedLittle {
    host: Arc<MockUiHost>,
    main: ardia_state::WindowId,
    little: ardia_state::WindowId,
    work: ardia_state::ProfileId,
    handle: WindowHandle<LittleArdiaWindowView>,
}

fn little_ardia_beside_a_work_profile(cx: &mut TestAppContext) -> SwitchedLittle {
    let host = host(cx);
    let main = host.store().snapshot().window_order[0].clone();
    let work = host
        .store()
        .dispatch(ardia_state::Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .expect("a profile")
        .profile
        .expect("a profile id");
    let state = host.store().snapshot();
    cx.update(|cx| crate::keybindings::sync(&state, cx));
    let little = host
        .open_window(WindowKind::LittleArdia, Some("https://news.example"))
        .expect("a little window");
    let shared: Arc<dyn UiHost> = host.clone();
    let handle = cx
        .update(|cx| {
            open_little_ardia_window(
                shared,
                OpenWindowTarget {
                    window_id: little.clone(),
                    ..OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("little ardia opens")
        .downcast::<LittleArdiaWindowView>()
        .expect("a little ardia window");
    handle
        .update(cx, |_, window, _| window.activate_window())
        .expect("open");
    cx.run_until_parked();
    SwitchedLittle {
        host,
        main,
        little,
        work,
        handle,
    }
}

impl SwitchedLittle {
    fn press(&self, cx: &mut TestAppContext, command: &str) {
        let state = self.host.store().snapshot();
        let map = state.shortcut_map(ardia_state::shortcuts::Platform::current());
        let keys =
            crate::keybindings::keystroke(map.primary(command).expect("bound")).expect("typeable");
        cx.simulate_keystrokes(self.handle.into(), &keys);
        cx.run_until_parked();
    }

    fn shows_the_page_in_work(&self) -> ardia_state::TabId {
        let state = self.host.store().snapshot();
        let page = state.active_tab(self.little.as_str()).expect("a page");
        assert_eq!(page.profile_id, self.work);
        assert_eq!(page.url, "https://news.example");
        assert_eq!(state.windows[&self.little].tab_ids, vec![page.id.clone()]);
        page.id.clone()
    }

    fn opened_in_work(&self, page: &ardia_state::TabId) {
        assert!(
            self.host
                .calls()
                .contains(&HostCall::LittleToMain(self.little.clone()))
        );
        let state = self.host.store().snapshot();
        assert!(!state.windows.contains_key(&self.little));
        assert_eq!(state.tabs[page].window_id, self.main);
        assert_eq!(state.windows[&self.main].profile_id, self.work);
        assert_eq!(
            state.active_tab(self.main.as_str()).map(|t| t.id.clone()),
            Some(page.clone())
        );
    }
}

#[gpui::test]
fn little_ardia_opens_in_ardia_in_the_profile_its_keys_switched_to(cx: &mut TestAppContext) {
    let little = little_ardia_beside_a_work_profile(cx);
    little.press(cx, "nextProfile");
    let page = little.shows_the_page_in_work();
    little.press(cx, "openFile");
    little.opened_in_work(&page);
}

#[gpui::test]
fn little_ardia_open_button_follows_a_profile_picked_by_its_number_key(cx: &mut TestAppContext) {
    let little = little_ardia_beside_a_work_profile(cx);
    let pick = format!("switchProfile:{}", little.work);
    little.press(cx, &pick);
    let page = little.shows_the_page_in_work();
    click(cx, little.handle.into(), "little-open");
    little.opened_in_work(&page);
}

#[gpui::test]
fn import_walks_the_old_choose_and_profiles_steps(cx: &mut TestAppContext) {
    use crate::host_data::{ImportBrowser, ImportBrowserProfile};
    let host = host(cx);
    let profile = |id: &str, default: bool| ImportBrowserProfile {
        id: id.into(),
        name: id.into(),
        path: format!("/browsers/{id}"),
        email: None,
        is_default: default,
        ..Default::default()
    };
    host.set_import_browsers(None);
    let shared: Arc<dyn UiHost> = host.clone();
    let handle = cx
        .update(|cx| open_import_window(shared, cx))
        .expect("import opens")
        .downcast::<ImportWindowView>()
        .expect("an import window");
    cx.run_until_parked();
    assert!(host.calls().contains(&HostCall::RefreshImportBrowsers));
    assert!(
        bounds(cx, handle.into(), "import-source:chrome").is_none(),
        "still looking"
    );
    host.set_import_browsers(Some(vec![
        ImportBrowser {
            id: "arc".into(),
            name: "Arc".into(),
            profiles: vec![profile("Default", true)],
            kinds: vec!["bookmarks".into()],
            ..Default::default()
        },
        ImportBrowser {
            id: "chrome".into(),
            name: "Chrome".into(),
            profiles: vec![profile("Default", true), profile("Profile 1", false)],
            kinds: vec!["bookmarks".into()],
            ..Default::default()
        },
    ]));
    cx.run_until_parked();
    assert!(bounds(cx, handle.into(), "import-data:bookmarks").is_some());
    click(cx, handle.into(), "import-source:chrome");
    click(cx, handle.into(), "import-start");
    assert_eq!(
        handle
            .read_with(cx, |view, _| view.stage().clone())
            .expect("open"),
        Stage::Profiles
    );
    click(cx, handle.into(), "import-profile:Profile 1");
    click(cx, handle.into(), "import-start");
    let plan = host
        .calls()
        .into_iter()
        .find_map(|call| match call {
            HostCall::RunImport(plan) => Some(plan),
            _ => None,
        })
        .expect("the import runs");
    assert_eq!(plan.source_name, "Chrome");
    assert_eq!(plan.kinds, vec!["bookmarks".to_owned()]);
    assert_eq!(
        plan.profiles
            .iter()
            .map(|p| p.id.as_str())
            .collect::<Vec<_>>(),
        ["Default", "Profile 1"]
    );
    assert_eq!(
        plan.target,
        Some(host.store().snapshot().last_active_profile())
    );
    click(cx, handle.into(), "import-cancel");
    assert!(
        host.calls().contains(&HostCall::CancelImport),
        "Cancel aborts the running import"
    );
}

#[gpui::test]
fn onboarding_opens_on_the_intro_and_lands_on_the_source_question(cx: &mut TestAppContext) {
    let host = host(cx);
    let shared: Arc<dyn UiHost> = host;
    let handle = cx
        .update(|cx| open_onboarding_window(shared, cx))
        .expect("onboarding opens")
        .downcast::<OnboardingWindowView>()
        .expect("an onboarding window");
    cx.run_until_parked();
    let intro = bounds(cx, handle.into(), "onboarding-intro");
    eprintln!("intro {intro:?}");
    assert!(intro.is_some_and(|b| b.size.width > px(100.)));
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(400));
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
    eprintln!(
        "step {:?}",
        handle.read_with(cx, |view, _| view.step()).ok()
    );
    for selector in [
        "onboarding-active",
        "onboarding-actions",
        "onboarding-stage",
    ] {
        eprintln!("{selector} {:?}", bounds(cx, handle.into(), selector));
    }
}

#[gpui::test]
fn the_recorder_only_listens_to_its_own_window(cx: &mut TestAppContext) {
    let (host, handle) = settings(cx);
    click(cx, handle.into(), "settings-pane:Shortcuts");
    click(cx, handle.into(), "shortcut:newTab");
    let main = host.store().snapshot().window_order[0].clone();
    let shared: Arc<dyn UiHost> = host.clone();
    let browser = cx
        .update(|cx| {
            crate::open_browser_window(
                shared,
                OpenWindowTarget {
                    window_id: main,
                    background: true,
                    ..OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("browser opens");
    cx.run_until_parked();
    cx.simulate_keystrokes(browser, &crate::tests::support::chord("cmd-shift-y"));
    cx.run_until_parked();
    let state = host.store().snapshot();
    let map = state.shortcut_map(ardia_state::shortcuts::Platform::current());
    assert_eq!(
        map.primary("newTab").copied(),
        ardia_state::shortcuts::Shortcut::parse_glyphs("⌘T")
    );
    assert!(
        handle
            .read_with(cx, |view, _| view.recording().is_some())
            .expect("open")
    );
    click(cx, handle.into(), "settings-pane:General");
    assert!(
        handle
            .read_with(cx, |view, _| view.recording().is_none())
            .expect("open")
    );
}

#[gpui::test]
fn crash_reports_start_out_shared_on_a_first_run(cx: &mut TestAppContext) {
    let host = host(cx);
    let shared: Arc<dyn UiHost> = host;
    let handle = cx
        .update(|cx| open_onboarding_window(shared, cx))
        .expect("onboarding opens")
        .downcast::<OnboardingWindowView>()
        .expect("an onboarding window");
    cx.run_until_parked();
    let on = handle
        .update(cx, |view, _, _| {
            view.flow.go_to(crate::onboarding::Step::SearchPrivacy, 1);
            view.share()
        })
        .expect("open");
    assert!(on);
}

#[gpui::test]
fn continuing_from_the_engine_keeps_sharing_on(cx: &mut TestAppContext) {
    let host = host(cx);
    let shared: Arc<dyn UiHost> = host;
    let handle = cx
        .update(|cx| open_onboarding_window(shared, cx))
        .expect("onboarding opens")
        .downcast::<OnboardingWindowView>()
        .expect("an onboarding window");
    cx.run_until_parked();
    let on = handle
        .update(cx, |view, window, cx| {
            view.flow.go_to(crate::onboarding::Step::SearchPrivacy, 0);
            view.forward(window, cx);
            (view.flow.sub, view.share(), view.flow.extras.share)
        })
        .expect("open");
    assert_eq!(on, (1, true, None));
}

#[gpui::test]
fn the_plugins_step_installs_the_picked_plugins_then_continues(cx: &mut TestAppContext) {
    use crate::host::{OfficialPlugin, OfficialPluginState};
    use crate::onboarding::plugins_step::Phase;
    let _clock = SteppedMotionClock::enter();
    let host = host(cx);
    host.set_official_plugins(
        Some(vec![OfficialPlugin {
            name: "cli".into(),
            title: "Command Line".into(),
            blurb: "Drive Ardia from your terminal or an agent.".into(),
            icon: "terminal.fill".into(),
            state: OfficialPluginState::Available,
            version: Some("0.7.0".into()),
            update: None,
            example: None,
        }]),
        Some("offline".into()),
    );
    let shared: Arc<dyn UiHost> = host.clone();
    let handle = cx
        .update(|cx| open_onboarding_window(shared, cx))
        .expect("onboarding opens")
        .downcast::<OnboardingWindowView>()
        .expect("an onboarding window");
    cx.run_until_parked();
    handle
        .update(cx, |view, _, cx| {
            view.flow.go_to(crate::onboarding::Step::Plugins, 0);
            cx.notify();
        })
        .expect("open");
    settle_onboarding(cx, handle);
    assert!(bounds(cx, handle.into(), "onboarding-plugin-cli").is_some());
    click(cx, handle.into(), "onboarding-next");
    assert_eq!(
        handle
            .read_with(cx, |view, _| view.plugins_step.phase)
            .expect("open"),
        Phase::Failed
    );
    settle_onboarding(cx, handle);
    assert!(bounds(cx, handle.into(), "onboarding-plugin-retry-cli").is_some());
    host.set_official_plugins(
        Some(vec![OfficialPlugin {
            name: "cli".into(),
            title: "Command Line".into(),
            blurb: String::new(),
            icon: "terminal.fill".into(),
            state: OfficialPluginState::Available,
            version: None,
            update: None,
            example: None,
        }]),
        None,
    );
    settle_onboarding(cx, handle);
    click(cx, handle.into(), "onboarding-plugin-retry-cli");
    assert_eq!(
        handle
            .read_with(cx, |view, _| view.plugins_step.phase)
            .expect("open"),
        Phase::Installed
    );
    settle_onboarding(cx, handle);
    assert!(bounds(cx, handle.into(), "onboarding-skip").is_none());
    click(cx, handle.into(), "onboarding-next");
    assert_eq!(
        handle
            .read_with(cx, |view, _| (view.flow.step, view.plugins_step.phase))
            .expect("open"),
        (crate::onboarding::Step::Outro, Phase::Offer)
    );
}

#[gpui::test]
fn the_onboarding_theme_editor_fade_finishes_when_the_motion_clock_advances(
    cx: &mut TestAppContext,
) {
    let _clock = SteppedMotionClock::enter();
    crate::sidebar::motion_clock::advance(std::time::Duration::from_secs(10));
    let host = host(cx);
    let shared: Arc<dyn UiHost> = host;
    let handle = cx
        .update(|cx| open_onboarding_window(shared, cx))
        .expect("onboarding opens")
        .downcast::<OnboardingWindowView>()
        .expect("an onboarding window");
    cx.run_until_parked();
    let wants_at_start = handle
        .update(cx, |view, _, cx| {
            view.wants_frame = false;
            assert!(view.theme_editor_card(cx).is_some());
            view.wants_frame
        })
        .expect("open");
    assert!(wants_at_start, "editor fade starts requesting frames");
    crate::sidebar::motion_clock::advance(std::time::Duration::from_millis(200));
    let wants_after_advance = handle
        .update(cx, |view, _, cx| {
            view.wants_frame = false;
            assert!(view.theme_editor_card(cx).is_some());
            view.wants_frame
        })
        .expect("open");
    assert!(
        !wants_after_advance,
        "advancing the stepped motion clock completes the editor fade"
    );
}

#[gpui::test]
fn onboarding_imports_watch_only_their_own_run_and_free_the_tile_when_abandoned(
    cx: &mut TestAppContext,
) {
    use crate::host_data::{ImportProgress, ImportStage, StageState};
    use crate::onboarding::flow::Source;
    let host = host(cx);
    let mut earlier = ImportProgress::new(
        7,
        "Chrome",
        vec![ImportStage::new("bookmarks", "Bookmarks")],
    );
    earlier.stages[0].state = StageState::Done;
    earlier.finished = true;
    host.set_import_progress(Some(earlier));
    let shared: Arc<dyn UiHost> = host;
    let handle = cx
        .update(|cx| open_onboarding_window(shared, cx))
        .expect("onboarding opens")
        .downcast::<OnboardingWindowView>()
        .expect("an onboarding window");
    cx.run_until_parked();
    handle
        .update(cx, |view, _, cx| view.open_import(Source::Safari, cx))
        .expect("open");
    let (importing, this_run) = handle
        .read_with(cx, |view, _| (view.importing, view.this_import()))
        .expect("open");
    assert_eq!(importing, Some(Source::Safari));
    assert!(
        this_run.is_none(),
        "the earlier run isn't this import's success"
    );
    assert_eq!(
        cx.update(|cx| cx
            .try_global::<crate::import::PreferredSource>()
            .map(|p| p.0.clone())),
        Some("safari".to_owned())
    );
    cx.update(|cx| cx.set_global(crate::import::ImportWindowOpen(false)));
    cx.run_until_parked();
    assert_eq!(
        handle
            .read_with(cx, |view, _| view.importing)
            .expect("open"),
        None,
        "closing the picker without importing frees the tile"
    );
}

#[gpui::test]
fn a_finished_onboarding_import_keeps_its_result_when_settings_starts_another(
    cx: &mut TestAppContext,
) {
    use crate::host_data::{ImportProgress, ImportStage, StageState};
    use crate::onboarding::flow::Source;
    let host = host(cx);
    let run = |id: u64, source: &str, finished: bool| {
        let mut progress =
            ImportProgress::new(id, source, vec![ImportStage::new("bookmarks", "Bookmarks")]);
        if finished {
            progress.stages[0].state = StageState::Done;
            progress.finished = true;
        }
        progress
    };
    host.set_import_progress(Some(run(7, "Chrome", true)));
    let shared: Arc<dyn UiHost> = host.clone();
    let handle = cx
        .update(|cx| open_onboarding_window(shared, cx))
        .expect("onboarding opens")
        .downcast::<OnboardingWindowView>()
        .expect("an onboarding window");
    cx.run_until_parked();
    handle
        .update(cx, |view, _, cx| view.open_import(Source::Safari, cx))
        .expect("open");
    host.set_import_progress(Some(run(8, "Safari", true)));
    let accepted = handle
        .read_with(cx, |view, _| view.this_import().map(|p| p.run))
        .expect("open");
    assert_eq!(accepted, Some(8));
    host.set_import_progress(Some(run(9, "Arc", false)));
    let shown = handle
        .read_with(cx, |view, _| {
            view.this_import()
                .map(|p| (p.run, p.source.clone(), p.succeeded()))
        })
        .expect("open");
    assert_eq!(shown, Some((8, "Safari".to_owned(), true)));
}
