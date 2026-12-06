mod common;

use ardia_state::TabId;
use ardia_state::WindowId;
use ardia_state::actions::Action;
use ardia_state::model::TabPin;
use ardia_state::splits::SplitSide;
use common::{World, check_invariants};

fn top_app(w: &mut World, window: &WindowId, url: &str) -> TabId {
    let tab = w.open_tab(window, url);
    w.act(Action::SetPin {
        tab: tab.clone(),
        pin: Some(TabPin::TILE),
    });
    tab
}

fn is_tile(w: &World, tab: &TabId) -> bool {
    w.state.tabs[tab].pin.as_ref().is_some_and(TabPin::is_tile)
}

fn copy_beside(w: &World, anchor: &TabId, original: &TabId) -> TabId {
    let panes = w
        .state
        .split_of(anchor.as_str())
        .map(|s| s.tab_ids())
        .expect("the anchor is split");
    assert_eq!(panes.len(), 2, "{panes:?}");
    assert!(
        !panes.contains(original),
        "the Top App stays out of the split: {panes:?}"
    );
    panes
        .into_iter()
        .find(|p| p != anchor)
        .expect("a second pane")
}

#[test]
fn a_top_app_dropped_into_split_view_splits_a_copy_and_stays_pinned() {
    let mut w = World::new();
    let win = w.open();
    let mail = top_app(&mut w, &win, "https://mail.test/inbox");
    let page = w.open_tab(&win, "https://reading.test/");
    let tabs_before = w.state.tabs.len();
    w.act(Action::DropIntoSplit {
        tab: mail.clone(),
        anchor: page.clone(),
        side: SplitSide::Right,
    });
    assert!(is_tile(&w, &mail), "{:?}", w.state.tabs[&mail].pin);
    assert!(w.state.split_of(mail.as_str()).is_none());
    let copy = copy_beside(&w, &page, &mail);
    let made = &w.state.tabs[&copy];
    assert_eq!(made.url, "https://mail.test/inbox");
    assert_eq!(made.pin, None);
    assert_eq!(made.window_id, win);
    assert_eq!(made.profile_id, w.state.tabs[&mail].profile_id);
    assert_eq!(w.state.tabs.len(), tabs_before + 1);
    assert_eq!(w.state.split_of(page.as_str()).unwrap().tab_ids()[0], page);
    assert_eq!(w.active(&win), copy);
    check_invariants(&w.state);
}

#[test]
fn an_unloaded_top_app_dropped_into_split_view_splits_a_copy_and_stays_asleep() {
    let mut w = World::new();
    let win = w.open();
    let mail = top_app(&mut w, &win, "https://mail.test/inbox");
    let page = w.open_tab(&win, "https://reading.test/");
    w.act(Action::UnloadTopApp { tab: mail.clone() });
    assert!(!w.state.tabs[&mail].page.has_page());
    w.act(Action::DropIntoSplit {
        tab: mail.clone(),
        anchor: page.clone(),
        side: SplitSide::Left,
    });
    assert!(is_tile(&w, &mail));
    assert!(
        !w.state.tabs[&mail].page.has_page(),
        "the Top App stays unloaded"
    );
    let copy = copy_beside(&w, &page, &mail);
    assert_eq!(w.state.split_of(page.as_str()).unwrap().tab_ids()[0], copy);
    let made = &w.state.tabs[&copy];
    assert_eq!(made.url, "https://mail.test/inbox");
    assert_eq!(made.page.navigation(), Some("https://mail.test/inbox"));
    assert_eq!(made.pin, None);
    check_invariants(&w.state);
}

#[test]
fn a_top_app_dropped_into_a_split_that_already_holds_one_adds_a_copy_pane() {
    let mut w = World::new();
    let win = w.open();
    let mail = top_app(&mut w, &win, "https://mail.test/inbox");
    let page = w.open_tab(&win, "https://reading.test/");
    w.act(Action::DropIntoSplit {
        tab: mail.clone(),
        anchor: page.clone(),
        side: SplitSide::Right,
    });
    let first = copy_beside(&w, &page, &mail);
    w.act(Action::DropIntoSplit {
        tab: mail.clone(),
        anchor: first,
        side: SplitSide::Right,
    });
    let panes = w.state.split_of(page.as_str()).unwrap().tab_ids();
    assert_eq!(panes.len(), 3, "{panes:?}");
    assert!(!panes.contains(&mail));
    assert!(is_tile(&w, &mail));
    check_invariants(&w.state);
}

#[test]
fn a_full_split_refuses_a_top_app_without_leaving_a_stray_copy() {
    let mut w = World::new();
    let win = w.open();
    let mail = top_app(&mut w, &win, "https://mail.test/inbox");
    let panes: Vec<TabId> = (0..ardia_state::splits::MAX_SPLIT_PANES)
        .map(|i| w.open_tab(&win, &format!("https://p{i}.test/")))
        .collect();
    w.act(Action::SplitTabs {
        tabs: panes.clone(),
        orientation: ardia_state::model::Orientation::Horizontal,
    });
    let tabs_before = w.state.tabs.len();
    let refused = w.try_act(Action::DropIntoSplit {
        tab: mail.clone(),
        anchor: panes[0].clone(),
        side: SplitSide::Left,
    });
    assert!(refused.is_err());
    assert_eq!(w.state.tabs.len(), tabs_before);
    assert!(is_tile(&w, &mail));
}

#[test]
fn a_top_app_dropped_on_another_top_app_still_splits_the_tiles_themselves() {
    let mut w = World::new();
    let win = w.open();
    let mail = top_app(&mut w, &win, "https://mail.test/");
    let chat = top_app(&mut w, &win, "https://chat.test/");
    let tabs_before = w.state.tabs.len();
    w.act(Action::DropIntoSplit {
        tab: chat.clone(),
        anchor: mail.clone(),
        side: SplitSide::Right,
    });
    assert_eq!(
        w.state.split_of(mail.as_str()).map(|s| s.tab_ids()),
        Some(vec![mail.clone(), chat.clone()])
    );
    assert!(is_tile(&w, &mail) && is_tile(&w, &chat));
    assert_eq!(w.state.tabs.len(), tabs_before);
    check_invariants(&w.state);
}

#[test]
fn a_top_app_picked_for_an_empty_pane_fills_it_with_a_copy() {
    let mut w = World::new();
    let win = w.open();
    let mail = top_app(&mut w, &win, "https://mail.test/inbox");
    let page = w.open_tab(&win, "https://reading.test/");
    w.act(Action::ActivateTab { tab: page.clone() });
    w.act(Action::OpenSplitPane {
        window: win.clone(),
        side: SplitSide::Right,
        url: None,
    });
    let empty = w.active(&win);
    assert_ne!(empty, page, "the empty pane takes focus");
    w.act(Action::ReplaceSplitPane {
        pane: empty.clone(),
        tab: mail.clone(),
    });
    assert!(is_tile(&w, &mail));
    assert!(!w.state.tabs.contains_key(&empty), "the empty pane closes");
    let copy = copy_beside(&w, &page, &mail);
    assert_eq!(w.state.tabs[&copy].url, "https://mail.test/inbox");
    assert_eq!(w.state.tabs[&copy].pin, None);
    check_invariants(&w.state);
}

#[test]
fn a_regular_tab_dropped_into_split_view_still_moves_itself() {
    let mut w = World::new();
    let win = w.open();
    let page = w.open_tab(&win, "https://reading.test/");
    let other = w.open_tab(&win, "https://other.test/");
    let tabs_before = w.state.tabs.len();
    w.act(Action::DropIntoSplit {
        tab: other.clone(),
        anchor: page.clone(),
        side: SplitSide::Right,
    });
    assert_eq!(
        w.state.split_of(page.as_str()).map(|s| s.tab_ids()),
        Some(vec![page, other])
    );
    assert_eq!(w.state.tabs.len(), tabs_before);
}
