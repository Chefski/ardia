use ardia_state::Action;
use ardia_state::windows::WindowKind;
use gpui::{BackdropAppearance, TestAppContext, point, px};

use super::support::Browser;
use crate::UiHost;
use crate::mock::HostCall;

#[gpui::test]
fn the_browser_window_mounts_with_the_profile_backdrop(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let spec = browser
        .view(cx, |view| view.backdrop().shown().copied())
        .expect("a backdrop layer");
    let dark = browser.view(cx, |view| view.look().dark);
    assert_eq!(
        spec.appearance,
        if dark {
            BackdropAppearance::Dark
        } else {
            BackdropAppearance::Light
        }
    );
    assert!(spec.top.a > 0.0);
    let options = crate::window::window_options(crate::window::WindowSpec {
        bounds: gpui::Bounds::default(),
        title: "Ardia",
        lights: point(px(18.), px(23.)),
        min: gpui::size(px(500.), px(400.)),
        background: true,
        host_window: None,
        resizable: true,
        deep_color: true,
    });
    assert!(options.deep_color);
    assert_eq!(
        options.window_background,
        crate::window::chrome_background()
    );
    assert!(!options.focus);
    assert!(
        browser
            .host
            .calls()
            .contains(&HostCall::Register(browser.window.clone()))
    );
}

#[gpui::test]
fn the_docked_layout_matches_the_dia_frame(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let sidebar = browser.bounds(cx, "sidebar").expect("a sidebar");
    assert_eq!(sidebar.origin.x, px(0.));
    assert_eq!(sidebar.size.width, px(190.));
    let card = browser.bounds(cx, "content-card").expect("a card");
    assert_eq!(card.origin, point(px(190.), px(9.)));
    let toolbar = browser.bounds(cx, "toolbar").expect("a toolbar");
    assert_eq!(toolbar.size.height, px(41.));
    let lights = browser.view(cx, |view| view.backdrop().lights());
    assert_eq!(lights, Some(point(px(18.), px(23.))));
}

#[gpui::test]
fn closing_a_window_in_the_store_removes_the_gpui_window(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::CloseWindow {
            window: browser.window.clone(),
        },
    );
    assert!(browser.handle.read_with(cx, |_, _| ()).is_err());
    assert!(
        browser
            .host
            .calls()
            .contains(&HostCall::Unregister(browser.window.clone()))
    );
}

#[gpui::test]
fn command_t_opens_a_new_tab_and_the_command_panel(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let before = browser.tab_count();
    browser.keys(cx, "cmd-t");
    assert_eq!(browser.tab_count(), before + 1);
    assert!(browser.view(cx, |view| view.panel().is_open()));
    assert!(browser.bounds(cx, "command-panel").is_some());
    assert!(browser.bounds(cx, "new-tab-page").is_some());
    browser.typed(cx, "ardia.dev");
    browser.keys(cx, "enter");
    assert!(!browser.view(cx, |view| view.panel().is_open()));
    let tab = browser.active();
    let navigated = browser.host.calls().into_iter().any(|call| {
        matches!(call, HostCall::Navigate { tab: ref t, ref input, .. } if *t == tab && input.contains("ardia.dev"))
    });
    assert!(navigated, "{:?}", browser.host.calls());
    assert!(
        browser
            .state()
            .tab(tab.as_str())
            .expect("tab")
            .url
            .contains("ardia.dev")
    );
}

#[gpui::test]
fn command_l_preselects_the_url_and_escape_closes_the_panel(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.keys(cx, "cmd-l");
    let (open, text, selection) = browser.view(cx, |view| {
        let panel = view.panel();
        (panel.is_open(), String::new(), panel.selected)
    });
    assert!(open);
    let input = browser.view(cx, |view| view.panel().input.clone());
    let (shown, range) = cx.read(|cx| {
        let input = input.read(cx);
        (input.text().to_owned(), input.selection())
    });
    assert_eq!(text, "");
    assert_eq!(selection, None);
    assert_eq!(shown, "https://example.com/docs/start");
    assert_eq!(range, 0..shown.len());
    browser.keys(cx, "escape");
    assert!(!browser.view(cx, |view| view.panel().is_open()));
    let bar = browser
        .state()
        .window(browser.window.as_str())
        .expect("window")
        .chrome
        .command_bar
        .clone();
    assert!(!bar.open);
}

#[gpui::test]
fn the_menu_bar_command_bar_item_opens_the_panel_with_the_url_selected(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::SetPopover {
            window: browser.window.clone(),
            popover: Some(ardia_state::windows::Popover::Custom(
                "command:focusCommandBar".into(),
            )),
        },
    );
    assert!(browser.view(cx, |view| view.panel().is_open()));
    let input = browser.view(cx, |view| view.panel().input.clone());
    let shown = cx.read(|cx| input.read(cx).text().to_owned());
    assert_eq!(shown, "https://example.com/docs/start");
    browser.keys(cx, "escape");
    assert!(!browser.view(cx, |view| view.panel().is_open()));
}

#[gpui::test]
fn suggestions_complete_inline_and_navigate_with_the_keyboard(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let profile = browser
        .state()
        .window(browser.window.as_str())
        .expect("window")
        .profile_id
        .clone();
    browser.act(
        cx,
        Action::RecordVisit {
            profile,
            url: "https://github.com/ardia-browser/ardia".into(),
            title: "Ardia on GitHub".into(),
            favicon: None,
        },
    );
    browser.keys(cx, "cmd-l");
    browser.typed(cx, "githu");
    let (items, completion) = browser.view(cx, |view| {
        (
            view.panel().result.items.len(),
            view.panel().result.completion.clone(),
        )
    });
    assert!(items >= 1);
    assert!(
        !completion.is_empty(),
        "inline completion for a history hit"
    );
    let input = browser.view(cx, |view| view.panel().input.clone());
    let (typed, has_completion) = cx.read(|cx| {
        let input = input.read(cx);
        (input.typed().to_owned(), input.has_completion())
    });
    assert_eq!(typed, "githu");
    assert!(has_completion);
    browser.keys(cx, "backspace");
    let has_completion = cx.read(|cx| input.read(cx).has_completion());
    assert!(!has_completion, "deleting removes the inline completion");
    browser.typed(cx, "b");
    let has_completion = cx.read(|cx| input.read(cx).has_completion());
    assert!(has_completion, "typing again brings the completion back");
    browser.keys(cx, "down");
    browser.keys(cx, "up");
    browser.keys(cx, "enter");
    let tab = browser.active();
    let url = browser.state().tab(tab.as_str()).expect("tab").url.clone();
    assert!(
        url.contains("github.com"),
        "{url} after {:?}",
        browser.host.calls()
    );
}

#[gpui::test]
#[cfg(target_os = "macos")]
fn control_n_and_p_walk_the_command_bar_suggestions(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let profile = browser
        .state()
        .window(browser.window.as_str())
        .expect("window")
        .profile_id
        .clone();
    for (url, title) in [
        ("https://github.com/ardia-browser/ardia", "Ardia on GitHub"),
        ("https://github.com/zed-industries/zed", "Zed on GitHub"),
    ] {
        browser.act(
            cx,
            Action::RecordVisit {
                profile: profile.clone(),
                url: url.into(),
                title: title.into(),
                favicon: None,
            },
        );
    }
    browser.keys(cx, "cmd-l");
    browser.typed(cx, "github");
    let input = browser.view(cx, |view| view.panel().input.clone());
    let (rows, first) = browser.view(cx, |view| {
        (
            view.panel().result.items.len(),
            view.panel().selected_index(),
        )
    });
    assert!(rows >= 2, "{rows} rows");
    let caret = cx.read(|cx| input.read(cx).selection());
    browser.keys(cx, "ctrl-n");
    assert_eq!(
        browser.view(cx, |view| view.panel().selected_index()),
        first + 1
    );
    browser.keys(cx, "ctrl-p");
    assert_eq!(
        browser.view(cx, |view| view.panel().selected_index()),
        first
    );
    browser.keys(cx, "ctrl-v");
    assert_eq!(
        browser.view(cx, |view| view.panel().selected_index()),
        first,
        "Ctrl+V is Page Down in the field, not the next suggestion"
    );
    assert_eq!(
        cx.read(|cx| input.read(cx).text().to_owned()).get(..6),
        Some("github")
    );
    assert!(cx.read(|cx| input.read(cx).selection()).start <= caret.end);
}

#[gpui::test]
fn late_rows_wait_while_the_pointer_is_over_the_list(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let profile = browser
        .state()
        .window(browser.window.as_str())
        .expect("window")
        .profile_id
        .clone();
    browser.act(
        cx,
        Action::RecordVisit {
            profile,
            url: "https://github.com/ardia-browser/ardia".into(),
            title: "Ardia on GitHub".into(),
            favicon: None,
        },
    );
    browser.keys(cx, "cmd-l");
    browser.typed(cx, "githu");
    let keys = |view: &crate::window::browser_window::BrowserWindowView| {
        view.panel()
            .result
            .items
            .iter()
            .map(|s| s.key())
            .collect::<Vec<_>>()
    };
    let before = browser.view(cx, keys);
    assert!(!before.is_empty());
    let late = |handle: &gpui::WindowHandle<_>, cx: &mut TestAppContext, body: &'static str| {
        handle
            .update(
                cx,
                |view: &mut crate::window::browser_window::BrowserWindowView, _, cx| {
                    let state = std::sync::Arc::clone(&view.state);
                    let window = view.window_id.clone();
                    let (_, _, key) = view
                        .panel
                        .remote_request(&state, &window)
                        .expect("remote suggestions are asked for");
                    view.panel.take_remote(&key, body, &state, &window, 0, cx);
                },
            )
            .expect("open");
    };
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.panel_msg(crate::omnibox::PanelMsg::RowsHovered(true), window, cx)
        })
        .expect("open");
    late(
        &browser.handle,
        cx,
        r#"["githu",["github desktop","github copilot"]]"#,
    );
    assert_eq!(
        browser.view(cx, keys),
        before,
        "rows hold under the pointer"
    );
    assert!(browser.view(cx, |view| view.panel().rows_held()));
    browser.keys(cx, "down");
    let released = browser.view(cx, keys);
    assert_ne!(released, before, "the first arrow shows the waiting rows");
    let selected = browser.view(cx, |view| view.panel().selected_index());
    assert_eq!(
        released.get(selected),
        before.get(1),
        "the same press moves to the second shown row and keeps it in the new list"
    );
    late(&browser.handle, cx, r#"["githu",["github desktop"]]"#);
    assert!(
        !browser.view(cx, |view| view.panel().rows_held()),
        "released rows stay free while the pointer rests"
    );
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.panel_msg(crate::omnibox::PanelMsg::RowsHovered(false), window, cx);
            view.panel_msg(crate::omnibox::PanelMsg::RowsHovered(true), window, cx)
        })
        .expect("open");
    let shown = browser.view(cx, keys);
    late(
        &browser.handle,
        cx,
        r#"["githu",["github desktop","github copilot","github status"]]"#,
    );
    assert_eq!(browser.view(cx, keys), shown);
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.panel_msg(crate::omnibox::PanelMsg::RowsHovered(false), window, cx)
        })
        .expect("open");
    assert_ne!(
        browser.view(cx, keys),
        shown,
        "leaving the list shows the waiting rows"
    );
    assert!(!browser.view(cx, |view| view.panel().rows_held()));
}

#[gpui::test]
fn the_folder_title_box_starts_where_the_old_measurer_did(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.new_tab(cx, "https://one.example");
    let second = browser.new_tab(cx, "https://two.example");
    browser.act(
        cx,
        Action::CreateGroup {
            tabs: vec![first, second],
            name: "Kyrra".into(),
        },
    );
    browser.redraw(cx);
    let header = browser.bounds(cx, "group-header").expect("folder header");
    let title = browser.bounds(cx, "folder-title").expect("folder title");
    let from_row = f32::from(title.origin.x - header.origin.x);
    use ardia_theme::layout::sidebar;
    assert_eq!(
        from_row,
        sidebar::ROW_CONTENT_LEFT + sidebar::ROW_FAVICON + sidebar::ROW_TITLE_GAP
    );
    assert_eq!(
        sidebar::ROW_TITLE_GAP + crate::primitives::fade_label::LABEL_CELL_INSET,
        sidebar::DIA_ROW_TITLE_GAP,
        "the ink stays where the old label drew it"
    );
}

#[gpui::test]
#[cfg(target_os = "macos")]
fn closing_and_reopening_tabs_from_the_keyboard(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.new_tab(cx, "https://one.example");
    browser.new_tab(cx, "https://two.example");
    assert_eq!(browser.tab_count(), 3);
    browser.keys(cx, "cmd-w");
    assert_eq!(browser.tab_count(), 2);
    browser.keys(cx, "shift-cmd-t");
    assert_eq!(browser.tab_count(), 3);
    let state = browser.state();
    let reopened = state.active_tab(browser.window.as_str()).expect("active");
    assert!(reopened.url.contains("two.example"));
    browser.act(
        cx,
        Action::UpdatePage {
            tab: reopened.id.clone(),
            update: ardia_state::actions::PageUpdate {
                url: Some(reopened.url.clone()),
                ..Default::default()
            },
        },
    );
    browser.keys(cx, "cmd-1");
    assert!(
        browser
            .state()
            .active_tab(browser.window.as_str())
            .expect("active")
            .url
            .contains("example.com")
    );
    browser.keys(cx, "ctrl-tab");
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::command(crate::sidebar::tab_switcher::COMMIT_ID),
                window,
                cx,
            )
        })
        .expect("open");
    cx.run_until_parked();
    assert!(
        browser
            .state()
            .active_tab(browser.window.as_str())
            .expect("active")
            .url
            .contains("two.example")
    );
}

#[gpui::test]
#[cfg(target_os = "macos")]
fn command_s_hides_the_sidebar_and_the_edge_peeks_it_back(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.keys(cx, "cmd-s");
    assert!(!browser.state().sidebar_shown(browser.window.as_str()));
    browser
        .handle
        .update(cx, |view, _, _| view.dock.snap(0.0))
        .expect("open");
    browser.redraw(cx);
    assert!(browser.bounds(cx, "sidebar").is_none());
    let card = browser.bounds(cx, "content-card").expect("card");
    assert_eq!(card.origin.x, px(9.));
    let lights = browser
        .view(cx, |view| view.backdrop().lights())
        .expect("lights");
    assert!(lights.x < px(-100.));
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(crate::msg::Msg::EdgeHover(true), window, cx);
            assert!(!view.sidebar_edge.peek.gate.is_out());
            view.handle(crate::msg::Msg::EdgeHover(false), window, cx);
            view.handle(crate::msg::Msg::EdgeHover(true), window, cx);
            view.peek.snap(1.0);
        })
        .expect("open");
    browser.redraw(cx);
    let peek = browser
        .bounds(cx, "peek-sidebar")
        .expect("the floating sidebar");
    assert_eq!(peek.origin, point(px(9.), px(9.)));
    assert!(
        browser
            .state()
            .window(browser.window.as_str())
            .expect("window")
            .chrome
            .sidebar_peeking
    );
    browser.keys(cx, "cmd-s");
    assert!(browser.state().sidebar_shown(browser.window.as_str()));
}

#[gpui::test]
fn the_sidebar_peek_closes_two_hundred_ms_after_the_pointer_leaves(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.keys(cx, "cmd-s");
    browser
        .handle
        .update(cx, |view, _, _| view.dock.snap(0.0))
        .expect("open");
    browser.redraw(cx);
    let peeking = || {
        browser
            .state()
            .window(browser.window.as_str())
            .expect("window")
            .chrome
            .sidebar_peeking
    };
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(crate::msg::Msg::EdgeHover(false), window, cx);
            view.handle(crate::msg::Msg::EdgeHover(true), window, cx);
            view.handle(crate::msg::Msg::EdgeHover(false), window, cx);
        })
        .expect("open");
    cx.run_until_parked();
    assert!(peeking());
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(150));
    cx.run_until_parked();
    assert!(peeking());
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(crate::msg::Msg::EdgeHover(true), window, cx);
            view.handle(crate::msg::Msg::EdgeHover(false), window, cx);
        })
        .expect("open");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(150));
    cx.run_until_parked();
    assert!(peeking());
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(60));
    cx.run_until_parked();
    assert!(!peeking());
}

#[gpui::test]
fn the_tab_layouts_swap_between_sidebar_top_strip_and_arc(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.keys(cx, "shift-cmd-s");
    assert!(browser.bounds(cx, "tab-strip").is_some());
    assert!(browser.bounds(cx, "sidebar").is_none());
    let card = browser.bounds(cx, "content-card").expect("card");
    assert_eq!(card.origin.y, px(42.));
    browser.keys(cx, "shift-cmd-s");
    assert!(browser.bounds(cx, "sidebar").is_some());
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("addressBar", "sidebar"),
            from_sync: false,
        },
    );
    assert!(browser.bounds(cx, "toolbar").is_none());
    let card = browser.bounds(cx, "content-card").expect("card");
    assert_eq!(card.origin.y, px(9.));
    assert_eq!(
        browser.view(cx, |view| view.chrome_layout().map(|l| l.layout)),
        Some(ardia_state::model::EffectiveLayout::ArcSidebar)
    );
}

#[gpui::test]
#[cfg(target_os = "macos")]
fn switching_profiles_repaints_the_backdrop_and_the_tabs(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::CreateProfile {
            name: "Work".into(),
            color: Some(ardia_theme::ProfileColor::Green),
            icon: None,
        },
    );
    let before = browser
        .view(cx, |view| view.backdrop().target().copied())
        .expect("a backdrop");
    browser.keys(cx, "ctrl-2");
    let state = browser.state();
    let window = state.window(browser.window.as_str()).expect("window");
    assert_eq!(window.profile_id, state.profile_order[1]);
    let after = browser
        .view(cx, |view| view.backdrop().target().copied())
        .expect("a backdrop");
    assert_ne!(before.top, after.top);
    assert_eq!(state.view_tabs(browser.window.as_str(), None).len(), 1);
    browser.keys(cx, "ctrl-1");
    assert_eq!(
        browser
            .state()
            .window(browser.window.as_str())
            .expect("window")
            .profile_id,
        state.profile_order[0]
    );
}

#[gpui::test]
fn clearing_unpinned_tabs_offers_an_undo_toast(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.new_tab(cx, "https://one.example");
    browser.new_tab(cx, "https://two.example");
    browser.new_tab(cx, "https://three.example");
    assert_eq!(browser.tab_count(), 4);
    let divider = browser.bounds(cx, "clear-divider").expect("the divider");
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(divider.center(), None, gpui::Modifiers::none());
    visual.run_until_parked();
    browser.click(cx, "clear-unpinned");
    assert_eq!(browser.tab_count(), 1);
    let toasts = browser
        .state()
        .window(browser.window.as_str())
        .expect("window")
        .chrome
        .toasts
        .clone();
    assert_eq!(toasts.len(), 1);
    assert_eq!(toasts[0].message, "Cleared 3 Tabs");
    assert!(browser.bounds(cx, "toasts").is_some());
    browser.keys(cx, "shift-cmd-k");
    assert_eq!(browser.tab_count(), 1, "nothing left to clear");
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::ToastAction {
                    id: toasts[0].id,
                    command: "undoClearTabs".into(),
                },
                window,
                cx,
            )
        })
        .expect("open");
    cx.run_until_parked();
    assert_eq!(browser.tab_count(), 4);
    assert!(
        browser
            .state()
            .window(browser.window.as_str())
            .expect("window")
            .chrome
            .toasts
            .is_empty()
    );
}

#[gpui::test]
fn toasts_expire_on_their_own(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.keys(cx, "shift-cmd-c");
    assert_eq!(
        browser
            .state()
            .window(browser.window.as_str())
            .expect("window")
            .chrome
            .toasts
            .len(),
        1
    );
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("https://example.com/docs/start")
    );
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(
            crate::popovers::toast::TOAST_MS as u64 + 500,
        ));
    cx.run_until_parked();
    assert!(
        browser
            .state()
            .window(browser.window.as_str())
            .expect("window")
            .chrome
            .toasts
            .is_empty()
    );
}

fn window_toasts(browser: &Browser) -> Vec<ardia_state::windows::Toast> {
    browser
        .state()
        .window(browser.window.as_str())
        .expect("window")
        .chrome
        .toasts
        .iter()
        .cloned()
        .collect()
}

fn open_behind(browser: &Browser, cx: &mut TestAppContext, url: &str) -> ardia_state::TabId {
    let tab = browser
        .host
        .store()
        .dispatch(Action::NewTab {
            window: browser.window.clone(),
            tab: ardia_state::NewTab {
                url: Some(url.into()),
                background: true,
                ..ardia_state::NewTab::default()
            },
        })
        .expect("a tab")
        .tab
        .expect("a tab id");
    cx.run_until_parked();
    tab
}

fn note_opened_behind(browser: &Browser, cx: &mut TestAppContext, tab: &ardia_state::TabId) {
    browser.act(
        cx,
        Action::PushToast {
            window: browser.window.clone(),
            toast: crate::popovers::toast::new_tab_toast(tab, ardia_state::store::now_ms()),
        },
    );
}

#[gpui::test]
fn copied_and_new_tab_toasts_stack_top_centre_and_the_new_tab_one_goes_to_its_tab(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    browser.keys(cx, "shift-cmd-c");
    browser.keys(cx, "shift-cmd-c");
    let shown = window_toasts(&browser);
    assert_eq!(shown.len(), 1, "copying twice shows one toast");
    assert_eq!(
        shown[0].icon.as_deref(),
        Some(crate::popovers::toast::COPIED_ICON)
    );
    let opened = open_behind(&browser, cx, "https://opened.example/");
    note_opened_behind(&browser, cx, &opened);
    assert_eq!(window_toasts(&browser).len(), 2);
    browser.redraw(cx);
    let page = browser.bounds(cx, "page").expect("the page");
    let bars = [
        browser.bounds(cx, "toolbar"),
        browser.bounds(cx, "bookmarks-bar"),
    ]
    .into_iter()
    .flatten()
    .map(|bar| bar.bottom())
    .fold(page.top(), gpui::Pixels::max);
    let first = browser
        .bounds(cx, "toast-slot:0")
        .expect("the copied toast");
    let second = browser
        .bounds(cx, "toast-slot:1")
        .expect("the new tab toast");
    let margin = gpui::px(ardia_theme::layout::panel::POPOVER_MARGIN);
    assert!(
        (first.center().x - page.center().x).abs() <= gpui::px(1.0),
        "centred on the page: {first:?} in {page:?}"
    );
    assert!((second.center().x - page.center().x).abs() <= gpui::px(1.0));
    assert!(
        (first.top() - (bars + margin)).abs() <= gpui::px(1.0),
        "at the page's top, under its bars: {first:?} under {bars:?}"
    );
    assert!(
        second.top() >= first.bottom(),
        "the newer one below the older: {second:?} under {first:?}"
    );
    assert_eq!(
        first.size.height,
        gpui::px(ardia_theme::tokens::toast_layout::CAPSULE_HEIGHT),
        "a one-line toast is a capsule"
    );
    browser.click(cx, "new-tab-toast");
    assert_eq!(browser.active(), opened);
    assert!(
        window_toasts(&browser)
            .iter()
            .all(|toast| crate::popovers::toast::opened_tab(toast).is_none()),
        "pressing it goes to the tab and takes it away"
    );
}

#[gpui::test]
fn the_new_tab_toast_leaves_when_its_tab_is_shown_or_closed(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let shown_tab = open_behind(&browser, cx, "https://shown.example/");
    note_opened_behind(&browser, cx, &shown_tab);
    assert_eq!(window_toasts(&browser).len(), 1);
    browser.act(cx, Action::ActivateTab { tab: shown_tab });
    browser.redraw(cx);
    assert!(
        window_toasts(&browser).is_empty(),
        "showing the tab another way takes its toast away"
    );
    let closed_tab = open_behind(&browser, cx, "https://closed.example/");
    note_opened_behind(&browser, cx, &closed_tab);
    assert_eq!(window_toasts(&browser).len(), 1);
    browser.act(
        cx,
        Action::CloseTabs {
            tabs: vec![closed_tab],
            last_closes_window: false,
        },
    );
    browser.redraw(cx);
    assert!(
        window_toasts(&browser).is_empty(),
        "closing the tab takes it away"
    );
}

#[gpui::test]
fn a_focused_toast_button_keeps_a_two_button_toast_open(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let now = ardia_state::store::now_ms();
    let toast = ardia_state::windows::Toast {
        id: 4242,
        kind: ardia_state::windows::ToastKind::Info,
        message: "“Spinner” is using a lot of power".into(),
        action: Some("busyTab:4242".into()),
        icon: Some("bolt.fill".into()),
        created_at: now,
        expires_at: Some(now + 20_000),
    };
    let window = browser.window.clone();
    let shown = |browser: &Browser| {
        browser
            .state()
            .window(browser.window.as_str())
            .expect("window")
            .chrome
            .toasts
            .iter()
            .any(|t| t.id == 4242)
    };
    browser
        .handle
        .update(cx, |view, window_ref, cx| {
            window_ref.focus(&view.focus, cx);
            view.handle(
                crate::msg::Msg::Store(ardia_state::actions::Action::PushToast {
                    window: window.clone(),
                    toast: toast.clone(),
                }),
                window_ref,
                cx,
            )
        })
        .expect("open");
    cx.run_until_parked();
    assert!(shown(&browser));
    browser.keys(cx, "tab");
    assert_eq!(
        browser.view(cx, |view| view.ui().toast_hold.focused),
        Some(4242),
        "Tab moves focus onto the toast's first button"
    );
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(30_000));
    cx.run_until_parked();
    assert!(shown(&browser), "a focused button holds the toast open");
    browser.keys(cx, "tab");
    assert_eq!(
        browser.view(cx, |view| view.ui().toast_hold.focused),
        Some(4242)
    );
    browser
        .handle
        .update(cx, |view, window_ref, cx| window_ref.focus(&view.focus, cx))
        .expect("open");
    cx.run_until_parked();
    let hold = browser.view(cx, |view| view.ui().toast_hold);
    assert_eq!(hold.focused, None);
    assert!(hold.restarted(4242).is_some());
    assert!(shown(&browser), "leaving restarts the full hold");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(30_000));
    cx.run_until_parked();
    assert!(!shown(&browser), "the toast closes once nothing holds it");
}

#[gpui::test]
fn pins_groups_and_splits_reshape_the_sidebar(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    let second = browser.new_tab(cx, "https://two.example");
    let third = browser.new_tab(cx, "https://three.example");
    browser.keys(cx, "cmd-1");
    assert_eq!(browser.active(), first);
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.run_command("togglePin", window, cx)
        })
        .expect("open");
    cx.run_until_parked();
    assert!(
        browser
            .state()
            .tab(first.as_str())
            .expect("tab")
            .is_pinned()
    );
    assert!(browser.bounds(cx, "pinned-grid").is_some() || browser.bounds(cx, "sidebar").is_some());
    browser.act(
        cx,
        Action::CreateGroup {
            tabs: vec![second.clone(), third.clone()],
            name: "Reading".into(),
        },
    );
    let sections = crate::sidebar::model::sections(&browser.state(), browser.window.as_str());
    assert_eq!(sections.tiles.len(), 1);
    assert!(sections
        .unpinned
        .iter()
        .any(|entry| matches!(entry, crate::sidebar::model::Entry::Group { group, .. } if group.name == "Reading")));
    browser.act(
        cx,
        Action::RemoveFromGroups {
            tabs: vec![second.clone(), third.clone()],
        },
    );
    browser.act(
        cx,
        Action::SplitTabs {
            tabs: vec![second.clone(), third],
            orientation: ardia_state::model::Orientation::Horizontal,
        },
    );
    browser.act(
        cx,
        Action::ActivateTab {
            tab: second.clone(),
        },
    );
    let split = browser.bounds(cx, "split-view").expect("a split view");
    let card = browser.bounds(cx, "content-card").expect("card");
    assert_eq!(split.origin.x, card.origin.x);
    let split_id = browser
        .state()
        .split_of(second.as_str())
        .expect("split")
        .id
        .clone();
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::SplitDrag {
                    split: split_id.clone(),
                    handle: 0,
                    fraction: 0.7,
                },
                window,
                cx,
            )
        })
        .expect("open");
    cx.run_until_parked();
    let sizes: Vec<f64> = browser
        .state()
        .split(split_id.as_str())
        .expect("split")
        .slots
        .iter()
        .map(|slot| slot.size())
        .collect();
    assert!((sizes[0] - 0.7).abs() < 1e-6, "{sizes:?}");
}

#[gpui::test]
fn popovers_open_from_the_toolbar_and_the_sidebar(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::UpsertDownload {
            download: Box::new(ardia_state::downloads::Download {
                id: ardia_state::DownloadId::new("d-1"),
                url: "https://example.com/file.zip".into(),
                filename: "file.zip".into(),
                path: "/tmp/file.zip".into(),
                state: ardia_state::downloads::DownloadState::Downloading,
                paused: false,
                dangerous: None,
                received: 5_000_000.0,
                total: 10_000_000.0,
                speed: 1_000_000.0,
                mime_type: "application/zip".into(),
                profile: None,
                off_the_record: None,
                staging: None,
                start_time: None,
                file: None,
                extra: Default::default(),
            }),
        },
    );
    browser.click(cx, "downloads-button");
    assert!(browser.bounds(cx, "downloads-popover").is_some());
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::Download {
                    id: "d-1".into(),
                    command: ardia_engine::DownloadCommand::Pause,
                },
                window,
                cx,
            )
        })
        .expect("open");
    assert!(browser.host.calls().contains(&HostCall::Download {
        id: "d-1".into(),
        command: ardia_engine::DownloadCommand::Pause,
    }));
    browser.keys(cx, "escape");
    assert!(
        browser
            .state()
            .window(browser.window.as_str())
            .expect("window")
            .chrome
            .popover
            .is_none()
    );
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::TogglePopover(ardia_state::windows::Popover::SiteControls),
                window,
                cx,
            )
        })
        .expect("open");
    cx.run_until_parked();
    assert!(browser.bounds(cx, "site-controls").is_some());
    let tab = browser.active();
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::Zoom {
                    tab: tab.clone(),
                    step: 1,
                },
                window,
                cx,
            )
        })
        .expect("open");
    cx.run_until_parked();
    assert_eq!(browser.state().tab(tab.as_str()).expect("tab").zoom, 1.1);
    browser.keys(cx, "cmd-0");
    assert_eq!(browser.state().tab(tab.as_str()).expect("tab").zoom, 1.0);
}

#[gpui::test]
fn find_in_page_counts_matches_and_steps_through_them(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.keys(cx, "cmd-f");
    assert!(browser.bounds(cx, "find-bar").is_some());
    browser.typed(cx, "docs");
    let tab = browser.active();
    let find = browser
        .state()
        .tab(tab.as_str())
        .expect("tab")
        .live
        .find
        .clone();
    assert!(find.open);
    assert_eq!(find.query, "docs");
    assert_eq!(find.count, Some(3));
    assert_eq!(find.active, 1);
    browser.keys(cx, "enter");
    assert_eq!(
        browser
            .state()
            .tab(tab.as_str())
            .expect("tab")
            .live
            .find
            .active,
        2
    );
    browser.keys(cx, "shift-enter");
    assert_eq!(
        browser
            .state()
            .tab(tab.as_str())
            .expect("tab")
            .live
            .find
            .active,
        1
    );
    browser.keys(cx, "escape");
    assert!(
        !browser
            .state()
            .tab(tab.as_str())
            .expect("tab")
            .live
            .find
            .open
    );
    assert!(browser.host.calls().contains(&HostCall::StopFinding(tab)));
}

#[gpui::test]
fn the_tab_context_menu_renames_and_mutes(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::Menu(Some((
                    crate::msg::MenuTarget::Tab(tab.clone()),
                    point(px(60.), px(80.)),
                ))),
                window,
                cx,
            )
        })
        .expect("open");
    cx.run_until_parked();
    assert!(browser.bounds(cx, "context-menu").is_some());
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::Rename(Some(crate::msg::RenameTarget::Tab(tab.clone()))),
                window,
                cx,
            )
        })
        .expect("open");
    cx.run_until_parked();
    assert!(browser.bounds(cx, "context-menu").is_none());
    browser.typed(cx, "Docs Home");
    browser.keys(cx, "enter");
    assert_eq!(
        browser
            .state()
            .tab(tab.as_str())
            .expect("tab")
            .custom_title
            .as_deref(),
        Some("Docs Home")
    );
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::Mute {
                    tab: tab.clone(),
                    muted: true,
                },
                window,
                cx,
            )
        })
        .expect("open");
    assert!(browser.state().tab(tab.as_str()).expect("tab").muted);
}

#[gpui::test]
fn site_prompts_resolve_through_the_host(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.act(
        cx,
        Action::SetPrompts {
            tab: tab.clone(),
            prompts: vec![ardia_state::tabs::SitePrompt::Permission {
                kind: ardia_state::tabs::PermissionKind::Camera,
                origin: "https://meet.example".into(),
            }],
        },
    );
    assert!(browser.bounds(cx, "site-prompts").is_some());
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::Permission {
                    request: crate::popovers::prompts::request_id(
                        &view.state().tab(tab.as_str()).cloned().expect("tab"),
                        0,
                    ),
                    result: ardia_engine::PermissionResult::Accept,
                    remember: true,
                },
                window,
                cx,
            )
        })
        .expect("open");
    assert!(browser.host.calls().iter().any(|call| matches!(
        call,
        HostCall::Permission { request, result: ardia_engine::PermissionResult::Accept, .. } if request.ends_with("#0")
    )));
}

#[gpui::test]
fn dragging_the_sidebar_edge_resizes_it_within_limits(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(crate::msg::Msg::SidebarWidth(260.0), window, cx);
            view.handle(crate::msg::Msg::SidebarResized, window, cx)
        })
        .expect("open");
    cx.run_until_parked();
    assert_eq!(browser.state().settings.sidebar_width, 260.0);
    assert_eq!(
        browser.bounds(cx, "sidebar").expect("sidebar").size.width,
        px(260.)
    );
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(crate::msg::Msg::SidebarWidth(20.0), window, cx);
            view.handle(crate::msg::Msg::SidebarResized, window, cx)
        })
        .expect("open");
    cx.run_until_parked();
    assert_eq!(
        browser.state().settings.sidebar_width,
        f64::from(ardia_theme::layout::SIDEBAR_MIN_WIDTH)
    );
}

#[gpui::test]
fn the_peek_card_opens_over_the_page_and_closes_with_escape(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::OpenPeek {
            window: browser.window.clone(),
            url: "https://peek.example".into(),
            source: None,
        },
    );
    assert!(browser.bounds(cx, "peek-overlay").is_some());
    browser.keys(cx, "escape");
    assert!(browser.bounds(cx, "peek-overlay").is_none());
    let before = browser.tab_count();
    browser.act(
        cx,
        Action::OpenPeek {
            window: browser.window.clone(),
            url: "https://kept.example".into(),
            source: None,
        },
    );
    browser.keys(cx, "cmd-o");
    browser.settle_peek(cx);
    assert!(browser.bounds(cx, "peek-overlay").is_none());
    assert_eq!(browser.tab_count(), before + 1);
    assert!(
        browser
            .state()
            .active_tab(browser.window.as_str())
            .expect("active")
            .url
            .contains("kept.example")
    );
}

#[gpui::test]
fn native_page_views_mount_with_the_frame_radius(cx: &mut TestAppContext) {
    let browser = Browser::open_with(cx, |_| {});
    let tab = browser.active();
    browser.host.set_native_views(
        tab.clone(),
        Some(ardia_engine::NativeViewHandle(
            std::ptr::NonNull::<u8>::dangling().as_ptr().cast(),
        )),
        None,
    );
    browser.redraw(cx);
    let corners = browser
        .handle
        .read_with(cx, |view, cx| view.natives.corners(&tab, cx))
        .expect("open");
    assert_eq!(
        corners,
        Some(gpui::Corners {
            top_left: px(0.),
            top_right: px(0.),
            bottom_right: px(7.),
            bottom_left: px(7.),
        })
    );
    assert!(browser.bounds(cx, "web-placeholder").is_none());
}

#[gpui::test]
fn the_native_page_corner_nests_in_the_window_corner_at_every_page_frame(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.host.set_native_views(
        tab.clone(),
        Some(ardia_engine::NativeViewHandle(
            std::ptr::NonNull::<u8>::dangling().as_ptr().cast(),
        )),
        None,
    );
    let same = |radius: f32| Some(crate::WindowCorner::same(radius));
    let full_screen = Some(crate::WindowCorner {
        current: 0.0,
        windowed: 16.0,
    });
    for (window_corner, page_frame, radius, edge) in [
        (same(16.0), 0u8, 0.0, 16.0),
        (same(16.0), 1, 15.0, 16.0),
        (same(16.0), 4, 12.0, 16.0),
        (same(16.0), 9, 7.0, 16.0),
        (same(16.0), 12, 4.0, 16.0),
        (same(26.0), 9, 17.0, 26.0),
        (same(26.0), 12, 14.0, 26.0),
        (full_screen, 9, 7.0, 0.0),
        (full_screen, 0, 0.0, 0.0),
        (None, 9, 7.0, 16.0),
    ] {
        browser.host.set_window_corner(window_corner);
        browser.act(
            cx,
            Action::UpdateSettings {
                patch: ardia_state::settings::SettingsPatch::new().set("pageFrame", page_frame),
                from_sync: false,
            },
        );
        browser.redraw(cx);
        let (inset, laid, laid_edge, corners) = browser
            .handle
            .read_with(cx, |view, cx| {
                let layout = view.chrome_layout().expect("laid out");
                (
                    layout.frame.inset,
                    layout.frame.radius,
                    layout.window_edge_radius,
                    view.natives.corners(&tab, cx).expect("the page is mounted"),
                )
            })
            .expect("open");
        let case = format!("window {window_corner:?} frame {page_frame}");
        assert_eq!(inset, f32::from(page_frame), "{case}");
        assert_eq!(laid, radius, "{case}");
        assert_eq!(laid_edge, edge, "{case}");
        assert_eq!(
            (corners.bottom_left, corners.bottom_right),
            (px(radius), px(radius)),
            "{case}"
        );
    }
}

#[gpui::test]
fn zoom_follows_every_key_that_types_plus_minus_and_zero(cx: &mut TestAppContext) {
    use ardia_state::shortcuts::Platform;

    let browser = Browser::open(cx);
    let tab = browser.active();
    let zoom = |browser: &Browser| browser.state().tab(tab.as_str()).expect("tab").zoom;
    let mut presses = vec![
        ("cmd-=", 1.1),
        ("cmd--", 1.0),
        ("cmd-+", 1.1),
        ("cmd-0", 1.0),
    ];
    let unbound = if Platform::current().is_mac() {
        "ctrl-="
    } else {
        "super-="
    };
    if Platform::current() == Platform::Linux {
        presses.extend([("ctrl-add", 1.1), ("ctrl-subtract", 1.0), ("ctrl-add", 1.1)]);
        presses.push(("ctrl-0", 1.0));
    }
    for (keys, expected) in presses {
        browser.keys(cx, keys);
        assert_eq!(zoom(&browser), expected, "{keys}");
    }
    browser.keys(cx, unbound);
    assert_eq!(
        zoom(&browser),
        1.0,
        "{unbound} isn't the command key on {:?}",
        Platform::current()
    );
}

fn rebind(browser: &Browser, cx: &mut TestAppContext, id: &str, glyphs: &str) {
    browser.act(
        cx,
        ardia_state::Action::SetShortcut {
            id: id.to_owned(),
            shortcut: Some(ardia_state::shortcuts::Shortcut::parse_glyphs(glyphs).expect("keys")),
        },
    );
    browser.redraw(cx);
}

#[gpui::test]
fn a_rebound_shift_and_base_key_fires_on_its_symbol_where_the_layout_is_known(
    cx: &mut TestAppContext,
) {
    use ardia_state::shortcuts::Platform;

    let browser = Browser::open(cx);
    let tab = browser.active();
    let zoom = |browser: &Browser| browser.state().tab(tab.as_str()).expect("tab").zoom;
    rebind(&browser, cx, "zoomIn", "⇧⌘=");
    browser.keys(cx, "cmd-+");
    if Platform::current().is_mac() {
        assert_eq!(zoom(&browser), 1.1, "Shift and = reach GPUI as +");
    } else {
        assert_eq!(
            zoom(&browser),
            1.0,
            "without a live layout, Shift and = isn't guessed to be +"
        );
    }
    browser.keys(cx, "cmd-=");
    assert_eq!(
        zoom(&browser) > 1.0,
        Platform::current().is_mac(),
        "plain = is no longer Zoom In's"
    );
}

#[gpui::test]
fn an_exact_shifted_symbol_owns_its_key_over_one_made_from_shift_and_base(cx: &mut TestAppContext) {
    use ardia_state::shortcuts::ShiftLayer;

    let browser = Browser::open(cx);
    let tab = browser.active();
    let zoom = |browser: &Browser| browser.state().tab(tab.as_str()).expect("tab").zoom;
    cx.update(|cx| crate::keybindings::set_shift_layer(ShiftLayer::us(), cx));
    rebind(&browser, cx, "zoomIn", "⇧⌘[");
    rebind(&browser, cx, "zoomOut", "⇧⌘{");
    browser.keys(cx, "cmd-{");
    assert!(
        zoom(&browser) < 1.0,
        "Zoom Out's own ⇧⌘{{ owns cmd-{{ although Zoom In comes first, as in the menu"
    );
}

#[gpui::test]
fn on_azerty_an_explicit_shift_key_keeps_the_press_a_plain_key_shares(cx: &mut TestAppContext) {
    use ardia_state::shortcuts::ShiftLayer;

    let browser = Browser::open(cx);
    browser.new_tab(cx, "https://two.example/");
    browser.new_tab(cx, "https://three.example/");
    let before = browser.active();
    let azerty = ShiftLayer::from_keys([('&', '1'), ('é', '2'), ('-', '_'), ('=', '+')]);
    cx.update(|cx| crate::keybindings::set_shift_layer(azerty, cx));
    browser.redraw(cx);
    super::capture::capture_calls(&browser);
    browser.keys(cx, "cmd-2");
    assert_eq!(
        browser.active(),
        before,
        "Select Tab 2's ⌘2 is the press Capture's ⇧⌘2 owns on AZERTY"
    );
    assert!(
        !super::capture::capture_calls(&browser).is_empty(),
        "the press reaches Capture, as the menu sends it"
    );
}

#[gpui::test]
fn the_active_keyboard_layout_decides_what_a_shifted_key_types(cx: &mut TestAppContext) {
    use ardia_state::shortcuts::ShiftLayer;

    let browser = Browser::open(cx);
    let tab = browser.active();
    let zoom = |browser: &Browser| browser.state().tab(tab.as_str()).expect("tab").zoom;
    rebind(&browser, cx, "zoomIn", "⇧⌘7");
    browser.keys(cx, "cmd-/");
    assert_eq!(zoom(&browser), 1.0, "a US layout types & with Shift and 7");
    let norwegian = ShiftLayer::from_keys([('7', '/'), ('0', '='), ('+', '?')]);
    let changed = cx.update(|cx| crate::keybindings::set_shift_layer(norwegian.clone(), cx));
    assert!(changed);
    assert!(!cx.update(|cx| crate::keybindings::set_shift_layer(norwegian, cx)));
    browser.redraw(cx);
    browser.keys(cx, "cmd-/");
    assert_eq!(
        zoom(&browser),
        1.1,
        "a Norwegian layout types / with Shift and 7, and the bindings follow the switch"
    );
}

#[gpui::test]
fn every_core_shortcut_reaches_its_command(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    let windows = |browser: &Browser| browser.state().window_order.len();
    let before = windows(&browser);
    browser.keys(cx, "cmd-n");
    assert_eq!(windows(&browser), before + 1);
    browser.keys(cx, "shift-cmd-n");
    assert!(
        browser
            .state()
            .windows
            .values()
            .any(|w| w.kind == WindowKind::Incognito)
    );
    browser.keys(cx, "alt-cmd-n");
    assert!(
        browser
            .state()
            .windows
            .values()
            .any(|w| w.kind == WindowKind::LittleArdia)
    );
    browser.keys(cx, "cmd-r");
    browser.keys(cx, "shift-cmd-r");
    browser.keys(cx, "cmd-[");
    browser.keys(cx, "cmd-]");
    browser.keys(cx, "alt-cmd-i");
    browser.keys(cx, "cmd-,");
    let calls = browser.host.calls();
    for expected in [
        HostCall::Reload {
            tab: tab.clone(),
            hard: false,
        },
        HostCall::Reload {
            tab: tab.clone(),
            hard: true,
        },
        HostCall::Back(tab.clone()),
        HostCall::Forward(tab.clone()),
        HostCall::DevTools(tab.clone()),
        HostCall::Utility(crate::UtilityWindowKind::Settings),
    ] {
        assert!(
            calls.contains(&expected),
            "{expected:?} missing from {calls:?}"
        );
    }
    browser.keys(cx, "cmd-=");
    assert_eq!(browser.state().tab(tab.as_str()).expect("tab").zoom, 1.1);
    browser.keys(cx, "cmd--");
    assert_eq!(browser.state().tab(tab.as_str()).expect("tab").zoom, 1.0);
    browser.keys(cx, "cmd-+");
    assert_eq!(browser.state().tab(tab.as_str()).expect("tab").zoom, 1.1);
    browser.keys(cx, "cmd--");
    assert_eq!(browser.state().tab(tab.as_str()).expect("tab").zoom, 1.0);
    browser.keys(cx, "cmd-d");
    let profile = browser
        .state()
        .tab(tab.as_str())
        .expect("tab")
        .profile_id
        .clone();
    assert!(
        browser
            .state()
            .bookmarks_of(&profile)
            .is_some_and(|tree| tree.find_url("https://example.com/docs/start").is_some())
    );
    browser.keys(cx, "shift-cmd-w");
    assert!(
        browser
            .host
            .calls()
            .contains(&HostCall::CloseWindow(browser.window.clone()))
    );
}

#[gpui::test]
fn control_arrows_step_through_profiles(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::CreateProfile {
            name: "Work".into(),
            color: Some(ardia_theme::ProfileColor::Blue),
            icon: None,
        },
    );
    let order = browser.state().profile_order.clone();
    browser.keys(cx, "alt-cmd-right");
    assert_eq!(
        browser
            .state()
            .window(browser.window.as_str())
            .expect("window")
            .profile_id,
        order[1]
    );
    browser.keys(cx, "alt-cmd-left");
    assert_eq!(
        browser
            .state()
            .window(browser.window.as_str())
            .expect("window")
            .profile_id,
        order[0]
    );
}

#[gpui::test]
fn a_click_outside_a_popover_closes_it_and_the_popover_itself_stays_clickable(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::TogglePopover(ardia_state::windows::Popover::SiteControls),
                window,
                cx,
            )
        })
        .expect("open");
    cx.run_until_parked();
    let tab = browser.active();
    browser.click(cx, "site-controls");
    assert!(
        browser.bounds(cx, "site-controls").is_some(),
        "clicking the panel keeps it open"
    );
    browser.click(cx, "sidebar-empty");
    assert!(
        browser
            .state()
            .window(browser.window.as_str())
            .is_some_and(|w| w.chrome.popover.is_none())
    );
    assert!(
        browser.bounds(cx, "site-controls").is_some(),
        "the closed panel stays on screen while it fades out"
    );
    cx.executor().advance_clock(
        crate::primitives::tokens::duration::FAST + std::time::Duration::from_millis(20),
    );
    browser.redraw(cx);
    assert!(browser.bounds(cx, "site-controls").is_none());
    assert_eq!(browser.active(), tab);
}

#[gpui::test]
fn double_clicking_empty_sidebar_space_opens_a_new_tab(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let before = browser.tab_count();
    let empty = browser
        .bounds(cx, "sidebar-empty")
        .expect("empty space below the tabs");
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_event(gpui::MouseDownEvent {
        button: gpui::MouseButton::Left,
        position: empty.center(),
        modifiers: gpui::Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    visual.run_until_parked();
    assert_eq!(browser.tab_count(), before + 1);
}

#[gpui::test]
fn hiding_tabs_in_the_top_strip_layout_hides_the_strip(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.keys(cx, "shift-cmd-s");
    assert!(browser.bounds(cx, "tab-strip").is_some());
    browser.keys(cx, "cmd-s");
    assert!(browser.bounds(cx, "tab-strip").is_none());
    assert_eq!(
        browser.bounds(cx, "content-card").expect("card").origin.y,
        px(9.)
    );
    assert!(
        browser
            .view(cx, |view| view.backdrop().lights())
            .expect("lights")
            .x
            < px(-100.)
    );
}

fn handle_of(raw: usize) -> ardia_engine::NativeViewHandle {
    ardia_engine::NativeViewHandle(raw as *mut std::ffi::c_void)
}

#[gpui::test]
fn clicks_on_the_page_reach_its_native_view(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    let raw = std::ptr::NonNull::<u16>::dangling().as_ptr() as usize;
    browser
        .host
        .set_native_views(tab, Some(handle_of(raw)), None);
    browser.redraw(cx);
    let page = browser.bounds(cx, "page").expect("the page is laid out");
    assert!(
        cx.hit_test_native_view(browser.handle.into(), page.center())
            .is_some(),
        "a press on the page goes to its web view, not to GPUI"
    );
}

#[gpui::test]
fn a_page_held_in_full_screen_joins_its_new_window_only_once_it_is_back(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    let raw = 0x4000_0010usize;
    browser
        .host
        .set_native_views(tab.clone(), Some(handle_of(raw)), None);
    browser.redraw(cx);
    let first = browser
        .handle
        .update(cx, |_, window, _| window.window_handle().window_id())
        .expect("open");
    assert_eq!(
        cx.read(|cx| crate::window::native_views::NativeViews::owner_of(handle_of(raw), cx)),
        Some(first)
    );
    assert!(crate::window::native_views::set_held_elsewhere(handle_of(raw), true).is_none());
    browser.new_tab(cx, "https://stays.example");
    browser.act(cx, Action::ActivateTab { tab: tab.clone() });
    let other = browser
        .host
        .open_window(WindowKind::Main, Some("https://two.example"))
        .expect("a window");
    let shared: std::sync::Arc<dyn crate::UiHost> = browser.host.clone();
    let second = cx
        .update(|cx| {
            crate::open_browser_window(
                shared,
                crate::OpenWindowTarget {
                    window_id: other.clone(),
                    ..crate::OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("opens")
        .downcast::<crate::BrowserWindowView>()
        .expect("browser");
    cx.run_until_parked();
    browser
        .host
        .store()
        .dispatch(Action::MoveTab {
            tab: tab.clone(),
            window: other,
            index: 0,
        })
        .expect("moves");
    let activate = |cx: &mut TestAppContext| {
        second
            .update(cx, |view, window, cx| {
                view.handle(
                    crate::msg::Msg::Store(Action::ActivateTab { tab: tab.clone() }),
                    window,
                    cx,
                );
                window.refresh();
                window.window_handle().window_id()
            })
            .expect("open")
    };
    let second_id = activate(cx);
    cx.run_until_parked();
    browser.redraw(cx);
    assert_ne!(
        cx.read(|cx| crate::window::native_views::NativeViews::owner_of(handle_of(raw), cx)),
        Some(second_id),
        "the new window leaves a page in full screen where WebKit holds it"
    );
    assert!(
        crate::window::native_views::set_held_elsewhere(handle_of(raw), false).is_some(),
        "a page held elsewhere while its tab moved reports the move once full screen ends"
    );
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| crate::window::native_views::NativeViews::owner_of(handle_of(raw), cx)),
        Some(second_id),
        "the new window takes the page as soon as WebKit lets it go, without another redraw"
    );
}

#[gpui::test]
fn a_native_view_moves_between_windows_without_being_torn_out(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    let raw = std::ptr::NonNull::<u64>::dangling().as_ptr() as usize;
    browser
        .host
        .set_native_views(tab.clone(), Some(handle_of(raw)), None);
    browser.redraw(cx);
    let first = browser
        .handle
        .update(cx, |_, window, _| window.window_handle().window_id())
        .expect("open");
    assert_eq!(
        cx.read(|cx| crate::window::native_views::NativeViews::owner_of(handle_of(raw), cx)),
        Some(first)
    );
    browser.new_tab(cx, "https://stays.example");
    browser.act(cx, Action::ActivateTab { tab: tab.clone() });
    let other = browser
        .host
        .open_window(WindowKind::Main, Some("https://two.example"))
        .expect("a window");
    let shared: std::sync::Arc<dyn crate::UiHost> = browser.host.clone();
    let second = cx
        .update(|cx| {
            crate::open_browser_window(
                shared,
                crate::OpenWindowTarget {
                    window_id: other.clone(),
                    ..crate::OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("opens")
        .downcast::<crate::BrowserWindowView>()
        .expect("browser");
    cx.run_until_parked();
    browser
        .host
        .store()
        .dispatch(Action::MoveTab {
            tab: tab.clone(),
            window: other,
            index: 0,
        })
        .expect("moves");
    let second_id = second
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::Store(Action::ActivateTab { tab: tab.clone() }),
                window,
                cx,
            );
            window.refresh();
            window.window_handle().window_id()
        })
        .expect("open");
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| crate::window::native_views::NativeViews::owner_of(handle_of(raw), cx)),
        Some(second_id)
    );
    browser.redraw(cx);
    assert_eq!(
        cx.read(|cx| crate::window::native_views::NativeViews::owner_of(handle_of(raw), cx)),
        Some(second_id),
        "the old window lets go without taking the view back"
    );
}

#[gpui::test]
fn focusing_a_native_pane_makes_it_the_active_tab(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let left = browser.active();
    let right = browser.new_tab(cx, "https://right.example");
    let raw = std::ptr::NonNull::<u32>::dangling().as_ptr() as usize;
    browser
        .host
        .set_native_views(left.clone(), Some(handle_of(raw)), None);
    browser
        .host
        .set_native_views(right.clone(), Some(handle_of(raw + 64)), None);
    browser.act(
        cx,
        Action::SplitTabs {
            tabs: vec![left.clone(), right.clone()],
            orientation: ardia_state::model::Orientation::Horizontal,
        },
    );
    browser.act(cx, Action::ActivateTab { tab: left });
    browser.redraw(cx);
    browser
        .handle
        .update(cx, |view, window, cx| {
            let handle = view
                .natives
                .focus_handle(&right, cx)
                .expect("the right pane is attached");
            window.focus(&handle, cx);
        })
        .expect("open");
    cx.run_until_parked();
    browser.redraw(cx);
    assert_eq!(browser.active(), right);
}

#[gpui::test]
fn devtools_follows_engine_dock_layout_instead_of_fixed_right_split(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    let raw = std::ptr::NonNull::<u32>::dangling().as_ptr() as usize;
    browser
        .host
        .set_native_views(tab.clone(), Some(handle_of(raw)), Some(handle_of(raw + 64)));
    browser.redraw(cx);
    let container = browser.bounds(cx, "page").expect("page container bounds");
    let w = f32::from(container.size.width);
    let h = f32::from(container.size.height);

    browser.host.set_devtools_layout(
        tab.clone(),
        Some(ardia_engine::DevToolsLayout {
            devtools: ardia_engine::Rect {
                x: 0.0,
                y: 0.0,
                width: f64::from(w),
                height: f64::from(h),
            },
            page: ardia_engine::Rect {
                x: 0.0,
                y: 0.0,
                width: f64::from(w),
                height: f64::from((h * 0.5).round()),
            },
        }),
    );
    browser
        .host
        .signal()
        .emit(crate::host_data::HostTopics::PAGE);
    cx.run_until_parked();
    browser.redraw(cx);
    let page_pane = browser
        .bounds(cx, "page-pane")
        .expect("docked page-pane exists");
    let dt_pane = browser
        .bounds(cx, "devtools-pane")
        .expect("docked devtools-pane exists");
    assert!((f32::from(page_pane.size.width) - w).abs() < 2.0);
    assert!((f32::from(page_pane.size.height) - (h * 0.5).round()).abs() < 2.0);
    assert!((f32::from(dt_pane.size.width) - w).abs() < 2.0);
    assert!((f32::from(dt_pane.size.height) - h).abs() < 2.0);

    let dock_w = (w * 0.35).round();
    browser.host.set_devtools_layout(
        tab,
        Some(ardia_engine::DevToolsLayout {
            devtools: ardia_engine::Rect {
                x: 0.0,
                y: 0.0,
                width: f64::from(w),
                height: f64::from(h),
            },
            page: ardia_engine::Rect {
                x: f64::from(dock_w),
                y: 0.0,
                width: f64::from(w - dock_w),
                height: f64::from(h),
            },
        }),
    );
    browser
        .host
        .signal()
        .emit(crate::host_data::HostTopics::PAGE);
    cx.run_until_parked();
    browser.redraw(cx);
    let left_docked = browser
        .bounds(cx, "page-pane")
        .expect("left-docked page-pane exists");
    assert!((f32::from(left_docked.origin.x - container.origin.x) - dock_w).abs() < 2.0);
    assert!((f32::from(left_docked.size.width) - (w - dock_w)).abs() < 2.0);
    assert!((f32::from(left_docked.size.height) - h).abs() < 2.0);
}

#[gpui::test]
fn shift_ranges_keep_their_original_anchor(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let a = browser.active();
    let b = browser.new_tab(cx, "https://b.example");
    let c = browser.new_tab(cx, "https://c.example");
    let d = browser.new_tab(cx, "https://d.example");
    let e = browser.new_tab(cx, "https://e.example");
    browser.act(cx, Action::ActivateTab { tab: c.clone() });
    let pick = |browser: &Browser, cx: &mut TestAppContext, tab: &ardia_state::TabId| {
        browser
            .handle
            .update(cx, |view, window, cx| {
                view.handle(
                    crate::msg::Msg::PickTab {
                        tab: tab.clone(),
                        toggle: false,
                        range: true,
                    },
                    window,
                    cx,
                )
            })
            .expect("open");
        cx.run_until_parked();
    };
    pick(&browser, cx, &a);
    let selection = browser
        .state()
        .window(browser.window.as_str())
        .expect("window")
        .chrome
        .selection
        .clone();
    assert_eq!(selection.len(), 3);
    assert!(selection.contains(&a) && selection.contains(&b) && selection.contains(&c));
    pick(&browser, cx, &e);
    let selection = browser
        .state()
        .window(browser.window.as_str())
        .expect("window")
        .chrome
        .selection
        .clone();
    assert_eq!(selection, vec![c, d, e]);
}

#[gpui::test]
fn dropping_a_grouped_tab_elsewhere_lands_where_it_was_dropped(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let b = browser.new_tab(cx, "https://b.example");
    let c = browser.new_tab(cx, "https://c.example");
    let _d = browser.new_tab(cx, "https://d.example");
    let _e = browser.new_tab(cx, "https://e.example");
    let f = browser.new_tab(cx, "https://f.example");
    browser.act(
        cx,
        Action::CreateGroup {
            tabs: vec![b, c.clone()],
            name: "Pair".into(),
        },
    );
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::DropTab {
                    tab: c.clone(),
                    before: Some(f.clone()),
                    group: None,
                    pin: Some(false),
                },
                window,
                cx,
            )
        })
        .expect("open");
    cx.run_until_parked();
    let state = browser.state();
    let order = &state
        .window(browser.window.as_str())
        .expect("window")
        .tab_ids;
    let at = |id: &ardia_state::TabId| order.iter().position(|t| t == id).expect("listed");
    assert_eq!(at(&c) + 1, at(&f), "{order:?}");
    assert!(state.group_of(c.as_str()).is_none());
}

#[gpui::test]
fn the_command_bar_honours_the_tab_it_was_opened_for(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let blank = browser.new_tab(cx, "");
    let count = browser.tab_count();
    browser.act(
        cx,
        Action::SetCommandBar {
            window: browser.window.clone(),
            state: ardia_state::windows::CommandBarState {
                open: true,
                initial_text: String::new(),
                new_tab: Some(ardia_state::windows::NewTabTarget::Into(blank.clone())),
                placement: ardia_state::windows::CommandBarPlacementState::Field,
            },
        },
    );
    assert!(browser.view(cx, |view| view.panel().is_open()));
    browser.typed(cx, "into.example");
    browser.keys(cx, "enter");
    assert_eq!(browser.tab_count(), count, "no extra tab");
    assert!(
        browser
            .state()
            .tab(blank.as_str())
            .expect("tab")
            .url
            .contains("into.example")
    );
}

#[gpui::test]
fn a_new_command_bar_request_replaces_the_open_one(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.keys(cx, "cmd-l");
    browser.act(
        cx,
        Action::SetCommandBar {
            window: browser.window.clone(),
            state: ardia_state::windows::CommandBarState {
                open: true,
                initial_text: "replaced".into(),
                new_tab: None,
                placement: ardia_state::windows::CommandBarPlacementState::Field,
            },
        },
    );
    let input = browser.view(cx, |view| view.panel().input.clone());
    assert_eq!(cx.read(|cx| input.read(cx).text().to_owned()), "replaced");
}

#[gpui::test]
fn find_follows_the_active_tab_and_clears_cleanly(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    browser.keys(cx, "cmd-f");
    browser.typed(cx, "alpha");
    let second = browser.new_tab(cx, "https://second.example");
    browser.keys(cx, "cmd-f");
    browser.typed(cx, "beta");
    browser.act(cx, Action::ActivateTab { tab: first.clone() });
    let input = browser.view(cx, |view| view.find_input.clone());
    assert_eq!(cx.read(|cx| input.read(cx).text().to_owned()), "alpha");
    browser.keys(cx, "cmd-f");
    browser.keys(cx, "backspace");
    let find = browser
        .state()
        .tab(first.as_str())
        .expect("tab")
        .live
        .find
        .clone();
    assert!(find.open && find.query.is_empty());
    let calls = browser.host.calls();
    let stop = calls
        .iter()
        .rposition(|call| *call == HostCall::StopFinding(first.clone()));
    assert!(stop.is_some());
    assert_eq!(
        browser
            .state()
            .tab(second.as_str())
            .expect("tab")
            .live
            .find
            .query,
        "beta"
    );
}

#[gpui::test]
#[cfg(target_os = "macos")]
fn the_rename_field_takes_option_backspace_and_line_deletes(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::Rename(Some(crate::msg::RenameTarget::Tab(tab.clone()))),
                window,
                cx,
            )
        })
        .expect("open");
    cx.run_until_parked();
    browser.typed(cx, "Team docs.home x");
    browser.keys(cx, "alt-backspace");
    browser.keys(cx, "alt-left");
    browser.keys(cx, "cmd-backspace");
    browser.keys(cx, "enter");
    assert_eq!(
        browser
            .state()
            .tab(tab.as_str())
            .expect("tab")
            .custom_title
            .as_deref(),
        Some("docs.home")
    );
}

#[gpui::test]
fn renaming_in_the_top_strip_shows_the_editor(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.keys(cx, "shift-cmd-s");
    let tab = browser.active();
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::Rename(Some(crate::msg::RenameTarget::Tab(tab.clone()))),
                window,
                cx,
            )
        })
        .expect("open");
    cx.run_until_parked();
    assert!(browser.bounds(cx, "rename-input").is_some());
    browser.typed(cx, "Strip");
    browser.keys(cx, "enter");
    assert_eq!(
        browser
            .state()
            .tab(tab.as_str())
            .expect("tab")
            .custom_title
            .as_deref(),
        Some("Strip")
    );
}

#[gpui::test]
fn closing_with_a_download_in_flight_asks_first(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::UpsertDownload {
            download: Box::new(ardia_state::downloads::Download {
                id: ardia_state::DownloadId::new("d-2"),
                url: "https://example.com/big.iso".into(),
                filename: "big.iso".into(),
                path: String::new(),
                state: ardia_state::downloads::DownloadState::Downloading,
                paused: false,
                dangerous: None,
                received: 1.0,
                total: 10.0,
                speed: 0.0,
                mime_type: String::new(),
                profile: None,
                off_the_record: None,
                staging: None,
                start_time: None,
                file: None,
                extra: Default::default(),
            }),
        },
    );
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    assert!(
        !visual.simulate_close(),
        "the red button waits for the store"
    );
    visual.run_until_parked();
    assert!(
        !browser
            .host
            .calls()
            .contains(&HostCall::CloseWindow(browser.window.clone()))
    );
    assert!(browser.view(cx, |view| view.confirm_close));
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(crate::msg::Msg::ConfirmClose(true), window, cx)
        })
        .expect("open");
    cx.run_until_parked();
    assert!(
        browser
            .host
            .calls()
            .contains(&HostCall::CloseWindow(browser.window.clone()))
    );
}

#[gpui::test]
fn multiline_names_render_on_one_line(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.new_tab(cx, "https://lines.example");
    browser.act(
        cx,
        Action::CreateGroup {
            tabs: vec![tab],
            name: "Work\nReading".into(),
        },
    );
    browser.redraw(cx);
    assert!(browser.bounds(cx, "sidebar").is_some());
}

#[gpui::test]
fn tidy_tabs_on_the_divider_groups_by_site_and_undoes(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    for url in [
        "https://github.com/a",
        "https://github.com/b",
        "https://one.example",
        "https://two.example",
        "https://three.example",
        "https://four.example",
        "https://five.example",
    ] {
        browser.new_tab(cx, url);
    }
    assert!(browser.bounds(cx, "tidy-tabs").is_none(), "off by default");
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("tidyTabs", true),
            from_sync: false,
        },
    );
    let divider = browser.bounds(cx, "clear-divider").expect("the divider");
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(divider.center(), None, gpui::Modifiers::none());
    visual.run_until_parked();
    browser.click(cx, "tidy-tabs");
    let state = browser.state();
    assert_eq!(state.groups.len(), 1);
    let toasts = state
        .window(browser.window.as_str())
        .expect("window")
        .chrome
        .toasts
        .clone();
    assert_eq!(toasts.len(), 1);
    assert_eq!(toasts[0].message, "Tidied 2 Tabs into 1 Group");
    assert!(
        browser.bounds(cx, "tidy-tabs").is_none(),
        "nothing left to tidy"
    );
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::ToastAction {
                    id: toasts[0].id,
                    command: toasts[0].action.clone().unwrap_or_default().into(),
                },
                window,
                cx,
            )
        })
        .expect("open");
    cx.run_until_parked();
    assert!(browser.state().groups.is_empty());
}

#[gpui::test]
fn a_provider_or_history_scope_asks_no_engine_for_suggestions(cx: &mut TestAppContext) {
    use ardia_state::omnibox::site_search::{ScopeKind, SearchScope};
    let browser = Browser::open(cx);
    browser.keys(cx, "cmd-l");
    browser.typed(cx, "githu");
    let asks = |kind: Option<ScopeKind>, cx: &mut TestAppContext| {
        browser
            .handle
            .update(cx, |view, _, _| {
                view.panel.scope = kind.map(|kind| SearchScope {
                    kind,
                    name: "Notes".into(),
                    host: String::new(),
                    url: String::new(),
                    engine_id: None,
                    provider_id: Some("notes".into()),
                });
                let state = std::sync::Arc::clone(&view.state);
                view.panel.remote_request(&state, &view.window_id).is_some()
            })
            .expect("open")
    };
    assert!(asks(None, cx), "an unscoped query asks the engine");
    assert!(!asks(Some(ScopeKind::History), cx));
    assert!(!asks(Some(ScopeKind::Provider), cx));
}

#[gpui::test]
fn a_new_toast_stacks_under_a_held_one_and_each_keeps_its_own_timer(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let now = ardia_state::store::now_ms();
    let toast = |id: u64, life: i64| ardia_state::windows::Toast {
        id,
        kind: ardia_state::windows::ToastKind::Info,
        message: format!("toast {id}"),
        action: Some(format!("busyTab:{id}")),
        icon: None,
        created_at: now,
        expires_at: Some(now + life),
    };
    let window = browser.window.clone();
    let push = |toast: ardia_state::windows::Toast, cx: &mut TestAppContext| {
        browser.act(
            cx,
            Action::PushToast {
                window: window.clone(),
                toast,
            },
        );
    };
    push(toast(5001, 60_000), cx);
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::ToastHeld {
                    id: 5001,
                    by: crate::popovers::toast::HoldBy::Pointer,
                    held: true,
                },
                window,
                cx,
            )
        })
        .expect("open");
    push(toast(5002, 4_000), cx);
    cx.run_until_parked();
    let ids = |browser: &Browser| {
        browser
            .state()
            .window(browser.window.as_str())
            .expect("window")
            .chrome
            .toasts
            .iter()
            .map(|t| t.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ids(&browser),
        vec![5001, 5002],
        "the newer toast joins the stack under the older"
    );
    assert_eq!(
        browser.view(cx, |view| view.ui().toast_hold.hovered),
        Some(5001)
    );
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(10_000));
    cx.run_until_parked();
    assert_eq!(
        ids(&browser),
        vec![5001],
        "the newer one runs out while the held one stays"
    );
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::ToastHeld {
                    id: 5001,
                    by: crate::popovers::toast::HoldBy::Pointer,
                    held: false,
                },
                window,
                cx,
            )
        })
        .expect("open");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(61_000));
    cx.run_until_parked();
    assert!(
        ids(&browser).is_empty(),
        "let go, it gets its full time and goes"
    );
}

fn update_in_place_during_the_rise_out(cx: &mut TestAppContext, later: Option<i64>) {
    let browser = Browser::open(cx);
    crate::sidebar::motion_clock::step_by_hand();
    let now = crate::sidebar::motion_clock::now_ms();
    let progress = |expires_at: Option<i64>| ardia_state::windows::Toast {
        id: 6001,
        kind: ardia_state::windows::ToastKind::Info,
        message: "Translating to English…\n40%".into(),
        action: None,
        icon: None,
        created_at: now,
        expires_at,
    };
    let push = |toast: ardia_state::windows::Toast, cx: &mut TestAppContext| {
        browser.act(
            cx,
            Action::PushToast {
                window: browser.window.clone(),
                toast,
            },
        );
    };
    push(progress(Some(now + 1_000)), cx);
    browser.redraw(cx);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(1_001));
    cx.run_until_parked();
    let leaving = browser.view(cx, |view| view.toast_leaving_since(6001));
    push(progress(later.map(|later| now + later)), cx);
    browser.redraw(cx);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(
            crate::popovers::toast_motion::LEAVE_MS as u64 + 50,
        ));
    cx.run_until_parked();
    browser.redraw(cx);
    let still_shown = window_toasts(&browser).iter().any(|toast| toast.id == 6001);
    let leaving_after = browser.view(cx, |view| view.toast_leaving_since(6001));
    crate::sidebar::motion_clock::run_freely();
    assert!(leaving.is_some(), "its deadline started the rise-out");
    assert!(still_shown, "the update in place keeps the toast");
    assert_eq!(
        leaving_after, None,
        "and it shows again instead of staying faded out"
    );
}

#[gpui::test]
fn a_later_expiry_arriving_during_the_rise_out_keeps_the_toast(cx: &mut TestAppContext) {
    update_in_place_during_the_rise_out(cx, Some(60_000));
}

#[gpui::test]
fn an_update_without_expiry_arriving_during_the_rise_out_keeps_the_toast(cx: &mut TestAppContext) {
    update_in_place_during_the_rise_out(cx, None);
}

#[gpui::test]
fn a_toast_its_window_never_painted_is_dismissed_once_at_its_deadline(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    crate::sidebar::motion_clock::step_by_hand();
    let now = crate::sidebar::motion_clock::now_ms();
    browser.act(
        cx,
        Action::PushToast {
            window: browser.window.clone(),
            toast: ardia_state::windows::Toast {
                id: 6101,
                kind: ardia_state::windows::ToastKind::Info,
                message: "Saved".into(),
                action: None,
                icon: None,
                created_at: now,
                expires_at: Some(now + 1_000),
            },
        },
    );
    browser
        .handle
        .update(cx, |view, _, _| view.forget_toast_paint())
        .expect("open");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(1_001));
    cx.run_until_parked();
    let gone = window_toasts(&browser).iter().all(|toast| toast.id != 6101);
    let armed = browser.view(cx, |view| view.toast_timers_armed());
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(5_000));
    cx.run_until_parked();
    let armed_later = browser.view(cx, |view| view.toast_timers_armed());
    crate::sidebar::motion_clock::run_freely();
    assert!(gone, "with nothing to animate it goes at its deadline");
    assert_eq!((armed, armed_later), (0, 0), "and no timer keeps cycling");
}
