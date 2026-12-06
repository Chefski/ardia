use ardia_state::model::{TabLayout, TabPin};
use ardia_state::settings::SettingsPatch;
use ardia_state::{Action, NewTab, PageUpdate, TabId};
use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px};

use super::support::Browser;
use crate::UiHost;

fn selector(prefix: &str, tab: &TabId) -> &'static str {
    Box::leak(format!("{prefix}:{}", tab.as_str()).into_boxed_str())
}

fn audible(browser: &Browser, cx: &mut TestAppContext, tab: &TabId) {
    browser.act(
        cx,
        Action::UpdatePage {
            tab: tab.clone(),
            update: PageUpdate {
                audible: Some(true),
                ..PageUpdate::default()
            },
        },
    );
    browser.redraw(cx);
}

fn muted(browser: &Browser, tab: &TabId) -> bool {
    browser
        .state()
        .tab(tab.as_str())
        .map(|t| t.muted)
        .expect("the tab is open")
}

fn top_strip(cx: &mut TestAppContext) -> Browser {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::SetTabLayout {
            window: Some(browser.window.clone()),
            layout: TabLayout::Top,
        },
    );
    browser
}

fn press_twice_and_check(
    browser: &Browser,
    cx: &mut TestAppContext,
    name: &'static str,
    tab: &TabId,
    active: &TabId,
) {
    let count = browser.tab_count();
    assert!(!muted(browser, tab));
    browser.click(cx, name);
    assert!(muted(browser, tab), "{name} mutes the tab");
    assert_eq!(
        &browser.active(),
        active,
        "{name} leaves the selection alone"
    );
    assert_eq!(browser.tab_count(), count, "{name} closes nothing");
    browser.redraw(cx);
    browser.click(cx, name);
    assert!(!muted(browser, tab), "{name} unmutes the tab");
    assert_eq!(
        &browser.active(),
        active,
        "{name} leaves the selection alone"
    );
    assert_eq!(browser.tab_count(), count, "{name} closes nothing");
}

#[gpui::test]
fn a_rows_speaker_mutes_and_unmutes_a_background_tab_without_selecting_it(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let playing = browser.active();
    let shown = browser.new_tab(cx, "https://example.net/");
    audible(&browser, cx, &playing);
    press_twice_and_check(
        &browser,
        cx,
        selector("row-mute", &playing),
        &playing,
        &shown,
    );
}

#[gpui::test]
fn a_rows_speaker_inside_a_held_selection_does_not_pick_the_tab(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let playing = browser.active();
    let other = browser.new_tab(cx, "https://example.org/");
    let shown = browser.new_tab(cx, "https://example.net/");
    audible(&browser, cx, &playing);
    browser.act(
        cx,
        Action::SelectTabs {
            window: browser.window.clone(),
            tabs: vec![playing.clone(), other],
        },
    );
    browser.redraw(cx);
    press_twice_and_check(
        &browser,
        cx,
        selector("row-mute", &playing),
        &playing,
        &shown,
    );
}

#[gpui::test]
fn a_strip_chips_speaker_mutes_and_unmutes_a_background_tab_without_selecting_it(
    cx: &mut TestAppContext,
) {
    let browser = top_strip(cx);
    let playing = browser.active();
    let shown = browser.new_tab(cx, "https://example.net/");
    audible(&browser, cx, &playing);
    press_twice_and_check(
        &browser,
        cx,
        selector("strip-mute", &playing),
        &playing,
        &shown,
    );
}

#[gpui::test]
fn a_narrow_strip_chips_speaker_badge_mutes_without_selecting(cx: &mut TestAppContext) {
    let browser = top_strip(cx);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: SettingsPatch::new().set("tabStripMode", "classic"),
            from_sync: false,
        },
    );
    let shown = browser.active();
    let tabs: Vec<TabId> = (0..60)
        .map(|i| {
            let tab = browser
                .host
                .store()
                .dispatch(Action::NewTab {
                    window: browser.window.clone(),
                    tab: NewTab {
                        url: Some(format!("https://site{i}.example/page")),
                        background: true,
                        ..NewTab::default()
                    },
                })
                .expect("a tab")
                .tab
                .expect("a tab id");
            browser.act(
                cx,
                Action::UpdatePage {
                    tab: tab.clone(),
                    update: PageUpdate {
                        favicon: Some(Some(format!("https://site{i}.example/favicon.ico"))),
                        ..PageUpdate::default()
                    },
                },
            );
            tab
        })
        .collect();
    let playing = tabs[0].clone();
    audible(&browser, cx, &playing);
    assert!(
        browser
            .bounds(cx, selector("strip-mute", &playing))
            .is_none(),
        "the chip is narrow enough to drop its title"
    );
    press_twice_and_check(
        &browser,
        cx,
        selector("strip-badge-mute", &playing),
        &playing,
        &shown,
    );
    let chip = browser
        .bounds(cx, selector("strip-tab", &playing))
        .expect("the narrow chip");
    let badge = browser
        .bounds(cx, selector("strip-badge-mute", &playing))
        .expect("the speaker badge");
    assert!(
        !badge.contains(&chip.center()),
        "the badge {badge:?} covers the chip's centre {:?}",
        chip.center()
    );
    browser.click(cx, selector("strip-tab", &playing));
    assert_eq!(browser.active(), playing, "the chip's centre selects it");
    assert!(
        !muted(&browser, &playing),
        "the chip's centre does not mute"
    );
}

#[gpui::test]
fn a_split_view_panes_speaker_mutes_and_unmutes_without_switching_panes(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let playing = browser.new_tab(cx, "https://example.org/");
    let shown = browser.new_tab(cx, "https://example.net/");
    browser.act(
        cx,
        Action::SplitTabs {
            tabs: vec![playing.clone(), shown.clone()],
            orientation: ardia_state::model::Orientation::Horizontal,
        },
    );
    browser.act(cx, Action::ActivateTab { tab: shown.clone() });
    browser.settle_rows(cx);
    audible(&browser, cx, &playing);
    assert!(
        browser
            .bounds(cx, selector("split-pane", &playing))
            .is_some(),
        "the tabs share a Split View row"
    );
    press_twice_and_check(
        &browser,
        cx,
        selector("pane-mute", &playing),
        &playing,
        &shown,
    );
}

#[gpui::test]
fn a_narrow_split_view_panes_speaker_stays_under_the_pointer_and_mutes(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: SettingsPatch::new().set("sidebarWidth", 160.0),
            from_sync: false,
        },
    );
    let playing = browser.new_tab(cx, "https://example.org/");
    let shown = browser.new_tab(cx, "https://example.net/");
    browser.act(
        cx,
        Action::SplitTabs {
            tabs: vec![playing.clone(), shown.clone()],
            orientation: ardia_state::model::Orientation::Horizontal,
        },
    );
    browser.act(cx, Action::ActivateTab { tab: shown.clone() });
    browser.settle_rows(cx);
    audible(&browser, cx, &playing);
    let pane = browser
        .bounds(cx, selector("split-pane", &playing))
        .expect("the tabs share a Split View row");
    let icon = crate::sidebar::tab_row::PANE_ICON;
    let shape = crate::sidebar::tab_row::split_pane_shape();
    assert!(
        f32::from(pane.size.width)
            < crate::sidebar::tab_row::pane_controls_width(shape)
                + crate::sidebar::tab_row::pane_favicon_width(icon)
                + crate::sidebar::tab_row::pane_speaker_width(icon),
        "the pane {pane:?} is too narrow for the favicon, the speaker and the close button"
    );
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(point(px(1.), px(400.)), None, Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
    let resting = browser
        .bounds(cx, selector("pane-mute", &playing))
        .expect("the resting pane shows its speaker");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(resting.center(), None, Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
    let hovered = browser
        .bounds(cx, selector("pane-mute", &playing))
        .expect("the hovered pane keeps its speaker");
    assert_eq!(hovered, resting, "hovering the pane moved its speaker");
    let close = browser
        .bounds(cx, selector("split-pane-close", &playing))
        .expect("the hovered pane shows its close button");
    assert!(
        hovered.right() <= close.left(),
        "{hovered:?} runs under {close:?}"
    );
    assert!(
        close.right() <= pane.right(),
        "{close:?} spills past {pane:?}"
    );
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_click(resting.center(), Modifiers::none());
    visual.run_until_parked();
    assert!(
        muted(&browser, &playing),
        "the click where the speaker rested mutes"
    );
    assert_eq!(browser.active(), shown, "the click selects no pane");
}

#[gpui::test]
fn a_top_app_tiles_speaker_badge_mutes_without_selecting(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let playing = browser.active();
    browser.act(
        cx,
        Action::SetPin {
            tab: playing.clone(),
            pin: Some(TabPin::TILE),
        },
    );
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: SettingsPatch::new().set("showTopAppBadges", true),
            from_sync: false,
        },
    );
    let shown = browser.new_tab(cx, "https://example.net/");
    audible(&browser, cx, &playing);
    press_twice_and_check(
        &browser,
        cx,
        selector("tile-mute", &playing),
        &playing,
        &shown,
    );
}

#[gpui::test]
fn a_hovered_strip_chip_keeps_its_speaker_and_close_button_apart(cx: &mut TestAppContext) {
    let browser = top_strip(cx);
    let playing = browser.active();
    let shown = browser.new_tab(cx, "https://example.net/");
    audible(&browser, cx, &playing);
    let chip = browser
        .bounds(cx, selector("strip-tab", &playing))
        .expect("the strip chip");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(chip.center(), None, Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
    let speaker = browser
        .bounds(cx, selector("strip-mute", &playing))
        .expect("the speaker stays while hovered");
    let close = browser
        .bounds(cx, selector("strip-close", &playing))
        .expect("the hovered chip shows its close button");
    assert!(
        speaker.right() <= close.left(),
        "the speaker {speaker:?} runs under the close button {close:?}"
    );
    browser.click(cx, selector("strip-mute", &playing));
    assert!(muted(&browser, &playing));
    assert!(browser.state().tab(playing.as_str()).is_some());
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(chip.center(), None, Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
    browser.click(cx, selector("strip-close", &playing));
    assert!(
        browser.state().tab(playing.as_str()).is_none(),
        "the close button still closes"
    );
    assert_eq!(browser.active(), shown);
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(point(px(1.), px(400.)), None, Modifiers::none());
    visual.run_until_parked();
}

#[gpui::test]
fn a_hovered_rows_close_button_still_closes_a_playing_tab(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let playing = browser.active();
    let shown = browser.new_tab(cx, "https://example.net/");
    browser.act(
        cx,
        Action::ActivateTab {
            tab: playing.clone(),
        },
    );
    audible(&browser, cx, &playing);
    let row = super::support::tab_row(&browser, cx, &playing);
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(row.center(), None, Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
    let speaker = browser
        .bounds(cx, selector("row-mute", &playing))
        .expect("the speaker");
    let close = browser
        .bounds(cx, "row-close")
        .expect("the hovered row's close button");
    assert!(speaker.right() <= close.left());
    browser.click(cx, "row-close");
    assert!(browser.state().tab(playing.as_str()).is_none());
    assert_eq!(browser.active(), shown);
}
