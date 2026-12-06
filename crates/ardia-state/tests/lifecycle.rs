mod common;

use ardia_state::actions::{Action, ActionError, NewTab, PageUpdate, Topics};
use ardia_state::model::{Orientation, PageKind, SidebarSide, TabLayout, TabPin};
use ardia_state::settings::{AfterClosingTab, NewTabPosition, SettingsPatch};
use ardia_state::splits::SplitSide;
use ardia_state::windows::WindowKind;
use ardia_state::{TabId, WindowId};
use common::{World, check_invariants, reloaded};

#[test]
fn a_new_window_opens_one_blank_active_tab() {
    let mut w = World::new();
    let win = w.open();
    let window = &w.state.windows[&win];
    assert_eq!(window.kind, WindowKind::Main);
    assert_eq!(window.tab_ids.len(), 1);
    assert_eq!(w.active_url(&win), "");
    assert_eq!(w.state.focus_order[0], win);
    assert_eq!(w.state.last_profile_id.as_ref(), Some(&w.default_profile()));
    check_invariants(&w.state);
}

#[test]
fn new_tabs_follow_the_position_setting_and_their_opener() {
    let mut w = World::new();
    let win = w.open();
    let a = w.open_tab(&win, "a.com");
    let b = w.open_tab(&win, "b.com");
    assert_eq!(w.urls(&win), ["", "https://a.com", "https://b.com"]);
    assert_eq!(w.active(&win), b);
    let c1 = w.open_child(&win, &a, "c1.com", true);
    let c2 = w.open_child(&win, &a, "c2.com", true);
    assert_eq!(w.order(&win)[1..4], [a.clone(), c1.clone(), c2]);
    assert_eq!(w.active(&win), b, "background links keep the current tab");
    let front = w.open_child(&win, &a, "front.com", false);
    assert_eq!(
        w.order(&win)[2],
        front,
        "a foreground link opens right after its opener"
    );
    assert_eq!(w.active(&win), front);
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("newTabPosition", NewTabPosition::Top),
        from_sync: false,
    });
    let top = w.open_tab(&win, "top.com");
    assert_eq!(w.order(&win)[0], top);
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("newTabPosition", NewTabPosition::NextToCurrent),
        from_sync: false,
    });
    w.act(Action::ActivateTab { tab: c1.clone() });
    let next = w.open_tab(&win, "next.com");
    let order = w.order(&win);
    assert_eq!(
        order[order.iter().position(|t| *t == c1).unwrap() + 1],
        next
    );
    check_invariants(&w.state);
}

#[test]
fn typed_text_becomes_a_search_or_an_address() {
    let mut w = World::new();
    let win = w.open();
    let t = w.open_tab(&win, "rust borrow checker");
    assert!(
        w.state.tabs[&t]
            .url
            .starts_with("https://www.google.com/search?q=rust"),
        "{}",
        w.state.tabs[&t].url
    );
    let searched = w.state.tabs[&t].url.clone();
    w.act(Action::Navigate {
        tab: t.clone(),
        input: "example.com/path".into(),
    });
    assert_eq!(
        w.state.tabs[&t].url, searched,
        "the address changes when the page commits"
    );
    assert_eq!(
        w.state.tabs[&t].live.navigation.as_deref(),
        Some("https://example.com/path")
    );
    assert_eq!(w.state.tabs[&t].page.kind, PageKind::Loaded);
    w.act(Action::UpdatePage {
        tab: t.clone(),
        update: PageUpdate {
            url: Some("https://example.com/path".into()),
            ..PageUpdate::default()
        },
    });
    assert_eq!(w.state.tabs[&t].url, "https://example.com/path");
    assert_eq!(w.state.tabs[&t].live.navigation, None);
    assert!(matches!(
        w.try_act(Action::Navigate {
            tab: t,
            input: "   ".into()
        }),
        Err(ActionError::Invalid(_))
    ));
}

#[test]
fn closing_the_active_tab_follows_after_closing_tab() {
    let mut w = World::new();
    let win = w.open();
    let first = w.active(&win);
    let a = w.open_tab(&win, "a.com");
    let b = w.open_tab(&win, "b.com");
    let c = w.open_tab(&win, "c.com");
    w.act(Action::ActivateTab { tab: a.clone() });
    w.act(Action::ActivateTab { tab: c.clone() });
    w.close(&[&c]);
    assert_eq!(w.active(&win), a, "previously active is the default");
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("afterClosingTab", AfterClosingTab::TabAbove),
        from_sync: false,
    });
    w.act(Action::ActivateTab { tab: b.clone() });
    w.close(&[&b]);
    assert_eq!(w.active(&win), a);
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("afterClosingTab", AfterClosingTab::TabBelow),
        from_sync: false,
    });
    w.close(&[&a]);
    assert_eq!(w.active(&win), first, "nothing below falls back to above");
    check_invariants(&w.state);
}

#[test]
fn the_last_tab_either_closes_the_window_or_leaves_a_blank_one() {
    let mut w = World::new();
    let win = w.open();
    let only = w.active(&win);
    w.act(Action::Navigate {
        tab: only.clone(),
        input: "example.com".into(),
    });
    w.close(&[&only]);
    assert!(w.state.windows.contains_key(&win));
    assert_eq!(w.urls(&win), [""]);
    assert_eq!(w.state.closed.tabs.len(), 1);
    let blank = w.active(&win);
    w.act(Action::Navigate {
        tab: blank.clone(),
        input: "example.org".into(),
    });
    let out = w.act(Action::CloseTabs {
        tabs: vec![blank],
        last_closes_window: true,
    });
    assert_eq!(out.closed_windows, vec![win]);
    assert!(w.state.windows.is_empty());
    assert_eq!(w.state.closed.windows.len(), 1);
    w.act(Action::ReopenClosed { window: None });
    let back = w.state.window_order[0].clone();
    assert_eq!(w.urls(&back), ["https://example.org"]);
    check_invariants(&w.state);
}

#[test]
fn closing_a_pinned_tab_unloads_it_and_returns_home() {
    let mut w = World::new();
    let win = w.open();
    let mail = w.open_tab(&win, "mail.com");
    w.act(Action::SetPin {
        tab: mail.clone(),
        pin: Some(TabPin::TILE),
    });
    assert_eq!(w.order(&win)[0], mail, "pins move above regular tabs");
    assert_eq!(
        w.state.tabs[&mail].pinned_url.as_deref(),
        Some("https://mail.com")
    );
    w.act(Action::UpdatePage {
        tab: mail.clone(),
        update: PageUpdate {
            url: Some("https://mail.com/inbox/42".into()),
            ..PageUpdate::default()
        },
    });
    w.close(&[&mail]);
    let tab = &w.state.tabs[&mail];
    assert!(tab.page.is_asleep());
    assert_eq!(tab.url, "https://mail.com");
    assert_ne!(w.active(&win), mail);
    assert!(w.state.closed.tabs[0].pinned_tile);
    assert_eq!(w.state.closed.tabs[0].tab.url, "https://mail.com/inbox/42");
    w.act(Action::ReturnToPinnedUrl { tab: mail.clone() });
    assert_eq!(w.state.tabs[&mail].page.kind, PageKind::Loaded);
    check_invariants(&w.state);
}

#[test]
fn reopening_a_closed_tab_puts_it_back_where_it_was() {
    let mut w = World::new();
    let win = w.open();
    let _a = w.open_tab(&win, "a.com");
    let b = w.open_tab(&win, "b.com");
    let _c = w.open_tab(&win, "c.com");
    w.act(Action::SetMuted {
        tab: b.clone(),
        muted: true,
    });
    w.close(&[&b]);
    assert_eq!(w.urls(&win), ["", "https://a.com", "https://c.com"]);
    w.act(Action::ReopenClosed {
        window: Some(win.clone()),
    });
    assert_eq!(
        w.urls(&win),
        ["", "https://a.com", "https://b.com", "https://c.com"]
    );
    let back = w.active(&win);
    assert!(w.state.tabs[&back].muted);
    assert_eq!(
        w.state.tabs[&back].page.wake.as_deref(),
        Some(format!("restore:{b}").as_str())
    );
    assert!(w.state.closed.tabs.is_empty());
    assert!(matches!(
        w.try_act(Action::ReopenClosed { window: None }),
        Err(ActionError::Invalid(_))
    ));
    check_invariants(&w.state);
}

#[test]
fn reopening_a_tab_closed_from_a_group_puts_it_back_in_its_place_in_the_group() {
    for closed in 0..3 {
        let mut w = World::new();
        let win = w.open();
        w.open_tab(&win, "x.com");
        let members = [
            w.open_tab(&win, "a.com"),
            w.open_tab(&win, "b.com"),
            w.open_tab(&win, "c.com"),
        ];
        w.open_tab(&win, "y.com");
        w.act(Action::CreateGroup {
            tabs: members.to_vec(),
            name: "G".into(),
        });
        let group = w.state.groups.keys().next().cloned().expect("a group");
        let before = w.order(&win);
        w.close(&[&members[closed]]);
        assert_eq!(w.state.groups[&group].tab_ids.len(), 2);
        w.act(Action::ReopenClosed {
            window: Some(win.clone()),
        });
        let back = w.active(&win);
        let swap = |ids: &[TabId]| {
            ids.iter()
                .map(|id| {
                    if *id == members[closed] {
                        back.clone()
                    } else {
                        id.clone()
                    }
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            w.state.groups[&group].tab_ids,
            swap(&members),
            "group order after reopening member {closed}"
        );
        assert_eq!(
            w.order(&win),
            swap(&before),
            "window order after reopening member {closed}"
        );
        check_invariants(&w.state);
    }
}

#[test]
fn closing_a_window_saves_it_and_parks_its_pins_for_the_next_one() {
    let mut w = World::new();
    let win = w.open();
    let pin = w.open_tab(&win, "pinned.com");
    w.act(Action::SetPin {
        tab: pin,
        pin: Some(TabPin::TILE),
    });
    let a = w.open_tab(&win, "a.com");
    let b = w.open_tab(&win, "b.com");
    w.act(Action::CreateGroup {
        tabs: vec![a, b],
        name: "Work".into(),
    });
    w.act(Action::CloseWindow {
        window: win.clone(),
    });
    let closed = &w.state.closed.windows[0];
    assert_eq!(
        closed
            .tabs
            .iter()
            .map(|t| t.snapshot.url.as_str())
            .collect::<Vec<_>>(),
        ["", "https://a.com", "https://b.com"]
    );
    assert_eq!(closed.groups.len(), 1);
    assert_eq!(closed.groups[0].tab_indexes, [1, 2]);
    let profile = w.default_profile();
    assert_eq!(w.state.persisted.parked_pins[&profile].tabs.len(), 1);
    let next = w.open();
    assert!(w.state.persisted.parked_pins.is_empty());
    assert_eq!(w.urls(&next), ["https://pinned.com", ""]);
    let adopted = &w.state.tabs[&w.order(&next)[0]];
    assert!(adopted.page.is_asleep());
    assert!(adopted.is_pinned());
    w.act(Action::ReopenClosed { window: Some(next) });
    let restored = w.state.window_order.last().unwrap().clone();
    assert_eq!(
        w.urls(&restored),
        ["https://pinned.com", "", "https://a.com", "https://b.com"]
    );
    let group = w
        .state
        .groups
        .values()
        .find(|g| g.window_id == restored)
        .expect("the group came back");
    assert_eq!(group.name, "Work");
    assert_eq!(group.tab_ids.len(), 2);
    check_invariants(&w.state);
}

#[test]
fn splits_hold_two_to_three_panes_and_dissolve_below_two() {
    let mut w = World::new();
    let win = w.open();
    let a = w.open_tab(&win, "a.com");
    let _x = w.open_tab(&win, "x.com");
    let b = w.open_tab(&win, "b.com");
    let split = w
        .act(Action::SplitTabs {
            tabs: vec![a.clone(), b.clone()],
            orientation: Orientation::Horizontal,
        })
        .split
        .unwrap();
    let order = w.order(&win);
    let ia = order.iter().position(|t| *t == a).unwrap();
    assert_eq!(order[ia + 1], b, "split panes sit side by side");
    w.act(Action::OpenSplitPane {
        window: win.clone(),
        side: SplitSide::Right,
        url: Some("c.com".into()),
    });
    assert_eq!(w.state.splits[&split].pane_count(), 3);
    assert!(matches!(
        w.try_act(Action::OpenSplitPane {
            window: win.clone(),
            side: SplitSide::Right,
            url: None
        }),
        Err(ActionError::Invalid(_))
    ));
    let active = w.active(&win);
    w.act(Action::FocusPane {
        window: win.clone(),
        delta: 1,
    });
    assert_ne!(w.active(&win), active);
    w.close(&[&a]);
    assert_eq!(w.state.splits[&split].pane_count(), 2);
    check_invariants(&w.state);
    let panes = w.state.splits[&split].tab_ids();
    w.act(Action::RemoveFromSplit {
        tab: panes[0].clone(),
    });
    assert!(w.state.splits.is_empty());
    assert!(matches!(
        w.try_act(Action::SplitTabs {
            tabs: vec![b],
            orientation: Orientation::Vertical
        }),
        Err(ActionError::Invalid(_))
    ));
    check_invariants(&w.state);
}

#[test]
fn groups_gather_tabs_and_come_back_from_recently_closed() {
    let mut w = World::new();
    let win = w.open();
    let a = w.open_tab(&win, "a.com");
    let b = w.open_tab(&win, "b.com");
    let c = w.open_tab(&win, "c.com");
    let group = w
        .act(Action::CreateGroup {
            tabs: vec![a.clone(), c.clone()],
            name: " Reading ".into(),
        })
        .group
        .unwrap();
    assert_eq!(w.state.groups[&group].name, "Reading");
    let order = w.order(&win);
    let ia = order.iter().position(|t| *t == a).unwrap();
    assert_eq!(order[ia + 1], c, "grouped tabs are pulled together");
    w.act(Action::AddToGroup {
        group: group.clone(),
        tabs: vec![b.clone()],
    });
    assert_eq!(w.state.groups[&group].tab_ids.len(), 3);
    w.act(Action::RemoveFromGroups { tabs: vec![b] });
    assert_eq!(w.state.groups[&group].tab_ids, [a.clone(), c]);
    w.act(Action::CloseGroup { group });
    assert!(w.state.groups.is_empty());
    assert!(!w.state.tabs.contains_key(&a));
    assert_eq!(w.state.closed.groups.len(), 1);
    w.act(Action::ReopenClosed {
        window: Some(win.clone()),
    });
    let back = w.state.groups.values().next().expect("the group is back");
    assert_eq!(back.name, "Reading");
    assert_eq!(back.tab_ids.len(), 2);
    w.act(Action::Ungroup {
        group: back.id.clone(),
    });
    assert!(w.state.groups.is_empty());
    check_invariants(&w.state);
}

#[test]
fn profiles_switch_per_window_and_deleting_one_moves_windows_away() {
    let mut w = World::new();
    let win = w.open();
    let home = w.active(&win);
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .unwrap();
    assert!(matches!(
        w.try_act(Action::CreateProfile {
            name: "  ".into(),
            color: None,
            icon: None
        }),
        Err(ActionError::Invalid(_))
    ));
    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work.clone(),
    });
    assert_eq!(w.state.windows[&win].profile_id, work);
    let work_tab = w.active(&win);
    assert_ne!(work_tab, home);
    assert_eq!(w.state.tabs[&work_tab].profile_id, work);
    assert_eq!(w.state.last_active_profile(), work);
    let default = w.default_profile();
    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: default.clone(),
    });
    assert_eq!(
        w.active(&win),
        home,
        "each profile keeps its own active tab"
    );
    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work.clone(),
    });
    w.act(Action::DeleteProfile { profile: work });
    assert_eq!(w.state.windows[&win].profile_id, default);
    assert!(!w.state.tabs.contains_key(&work_tab));
    assert!(matches!(
        w.try_act(Action::DeleteProfile { profile: default }),
        Err(ActionError::Invalid(_))
    ));
    check_invariants(&w.state);
}

#[test]
fn turning_auto_hide_on_everywhere_drops_window_overrides() {
    let mut w = World::new();
    let win = w.open();
    w.act(Action::ToggleSidebar {
        window: win.clone(),
    });
    assert_eq!(w.state.windows[&win].auto_hide_tabs, Some(true));
    assert!(!w.state.sidebar_shown(win.as_str()));
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("autoHideTabs", true),
        from_sync: false,
    });
    assert_eq!(w.state.windows[&win].auto_hide_tabs, None);
    assert!(w.state.auto_hides_tabs(win.as_str()));
    let out = w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("autoHideTabs", true),
        from_sync: false,
    });
    assert!(
        out.changes.is_empty(),
        "setting a value it already has changes nothing"
    );
    let rejected = w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("sidebarWidth", "wide"),
        from_sync: false,
    });
    assert!(rejected.changes.is_empty());
}

#[test]
fn resending_the_global_auto_hide_value_keeps_a_window_hidden_by_hand() {
    let mut w = World::new();
    let win = w.open();
    assert!(!w.state.settings.auto_hide_tabs);
    w.act(Action::ToggleSidebar {
        window: win.clone(),
    });
    assert_eq!(w.state.windows[&win].auto_hide_tabs, Some(true));
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new()
            .set("tabLayout", TabLayout::Sidebar)
            .set("autoHideTabs", false)
            .set("appearance", "dark"),
        from_sync: false,
    });
    assert_eq!(w.state.windows[&win].auto_hide_tabs, Some(true));
    assert!(!w.state.sidebar_shown(win.as_str()));
}

#[test]
fn setting_global_tab_layout_clears_per_window_overrides_even_when_setting_matches() {
    let mut w = World::new();
    let win = w.open();
    assert_eq!(w.state.settings.tab_layout, TabLayout::Sidebar);
    w.act(Action::SetTabLayout {
        window: Some(win.clone()),
        layout: TabLayout::Top,
    });
    assert_eq!(w.state.windows[&win].tab_layout, Some(TabLayout::Top));
    assert_eq!(w.state.tab_layout(win.as_str()), TabLayout::Top);

    w.act(Action::SetTabLayout {
        window: None,
        layout: TabLayout::Sidebar,
    });
    assert_eq!(w.state.windows[&win].tab_layout, None);
    assert_eq!(w.state.tab_layout(win.as_str()), TabLayout::Sidebar);

    w.act(Action::SetTabLayout {
        window: Some(win.clone()),
        layout: TabLayout::Top,
    });
    assert_eq!(w.state.tab_layout(win.as_str()), TabLayout::Top);
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new()
            .set("tabLayout", TabLayout::Sidebar)
            .set("sidebarSide", SidebarSide::Right),
        from_sync: false,
    });
    assert_eq!(w.state.windows[&win].tab_layout, None);
    assert_eq!(w.state.tab_layout(win.as_str()), TabLayout::Sidebar);
    assert_eq!(w.state.sidebar_side(win.as_str()), SidebarSide::Right);
}

#[test]
fn a_rejected_tab_layout_write_keeps_window_overrides() {
    let mut w = World::new();
    let win = w.open();
    w.act(Action::SetTabLayout {
        window: Some(win.clone()),
        layout: TabLayout::Top,
    });
    let out = w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("tabLayout", "diagonal"),
        from_sync: false,
    });
    assert_eq!(w.state.windows[&win].tab_layout, Some(TabLayout::Top));
    assert_eq!(w.state.tab_layout(win.as_str()), TabLayout::Top);
    assert!(out.changes.is_empty(), "a rejected write changes nothing");
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("tabLayout", TabLayout::Sidebar),
        from_sync: false,
    });
    assert_eq!(w.state.windows[&win].tab_layout, None);
}

fn close_window_entry(w: &mut World, window: &ardia_state::WindowId) -> ardia_state::EntryId {
    w.act(Action::CloseWindow {
        window: window.clone(),
    });
    w.state
        .closed
        .windows
        .last()
        .map(|c| c.id.clone())
        .expect("a closed window entry")
}

#[test]
fn a_global_tab_layout_write_clears_the_override_of_a_closed_window() {
    let mut w = World::new();
    let _keep = w.open();
    let gone = w.open();
    w.open_tab(&gone, "a.com");
    w.act(Action::SetTabLayout {
        window: Some(gone.clone()),
        layout: TabLayout::Top,
    });
    let entry = close_window_entry(&mut w, &gone);
    w.act(Action::SetTabLayout {
        window: None,
        layout: TabLayout::Sidebar,
    });
    let back = w
        .act(Action::RestoreClosed {
            id: entry,
            window: None,
        })
        .window
        .expect("the reopened window");
    assert_eq!(w.state.windows[&back].tab_layout, None);
    assert_eq!(w.state.tab_layout(back.as_str()), TabLayout::Sidebar);
}

#[test]
fn a_global_auto_hide_change_clears_the_override_of_a_closed_window() {
    let mut w = World::new();
    let _keep = w.open();
    let gone = w.open();
    w.open_tab(&gone, "a.com");
    w.act(Action::ToggleSidebar {
        window: gone.clone(),
    });
    assert_eq!(w.state.windows[&gone].auto_hide_tabs, Some(true));
    let entry = close_window_entry(&mut w, &gone);
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("autoHideTabs", true),
        from_sync: false,
    });
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("autoHideTabs", false),
        from_sync: false,
    });
    let back = w
        .act(Action::RestoreClosed {
            id: entry,
            window: None,
        })
        .window
        .expect("the reopened window");
    assert_eq!(w.state.windows[&back].auto_hide_tabs, None);
    assert!(w.state.sidebar_shown(back.as_str()));
}

#[test]
fn clearing_unpinned_tabs_keeps_the_current_and_playing_ones_and_undoes() {
    let mut w = World::new();
    let win = w.open();
    let pin = w.open_tab(&win, "pinned.com");
    w.act(Action::SetPin {
        tab: pin,
        pin: Some(TabPin::Row),
    });
    let music = w.open_tab(&win, "music.com");
    w.act(Action::UpdatePage {
        tab: music,
        update: PageUpdate {
            audible: Some(true),
            ..PageUpdate::default()
        },
    });
    let _a = w.open_tab(&win, "a.com");
    let current = w.open_tab(&win, "current.com");
    w.act(Action::ClearUnpinned {
        window: win.clone(),
    });
    assert_eq!(
        w.urls(&win),
        [
            "https://pinned.com",
            "https://music.com",
            "https://current.com"
        ]
    );
    assert_eq!(w.active(&win), current);
    w.act(Action::UndoClear {
        window: win.clone(),
    });
    assert_eq!(
        w.urls(&win),
        [
            "https://pinned.com",
            "https://music.com",
            "https://a.com",
            "https://current.com"
        ],
        "blank tabs aren't worth bringing back"
    );
    assert!(
        w.state.closed.tabs.is_empty(),
        "undo takes the entries back out of recently closed"
    );
    assert!(matches!(
        w.try_act(Action::UndoClear {
            window: win.clone()
        }),
        Err(ActionError::Invalid(_))
    ));
    check_invariants(&w.state);
}

#[test]
fn a_clear_stays_undoable_until_the_window_changes_or_its_entries_go() {
    let mut w = World::new();
    let win = w.open();
    let _a = w.open_tab(&win, "a.com");
    let _b = w.open_tab(&win, "b.com");
    let current = w.open_tab(&win, "current.com");
    w.act(Action::ClearUnpinned {
        window: win.clone(),
    });
    assert!(ardia_state::closed::can_undo_clear(&w.state, &win));
    w.act(Action::SetPin {
        tab: current,
        pin: Some(TabPin::Row),
    });
    assert!(
        !ardia_state::closed::can_undo_clear(&w.state, &win),
        "pinning a tab after the clear changes the window"
    );
    let before = w.order(&win);
    assert!(matches!(
        w.try_act(Action::UndoClear {
            window: win.clone()
        }),
        Err(ActionError::Invalid(_))
    ));
    assert_eq!(
        w.order(&win),
        before,
        "Undo Clear doesn't apply once it can't"
    );
    let mut w = World::new();
    let win = w.open();
    let _a = w.open_tab(&win, "a.com");
    let _current = w.open_tab(&win, "current.com");
    w.act(Action::ClearUnpinned {
        window: win.clone(),
    });
    assert!(ardia_state::closed::can_undo_clear(&w.state, &win));
    w.act(Action::ClearRecentlyClosed { window: None });
    assert!(!ardia_state::closed::can_undo_clear(&w.state, &win));
}

#[test]
fn peeks_float_over_the_page_until_promoted() {
    let mut w = World::new();
    let win = w.open();
    let source = w.open_tab(&win, "source.com");
    let peek = w
        .act(Action::OpenPeek {
            window: win.clone(),
            url: "peek.com".into(),
            source: Some(source.clone()),
        })
        .tab
        .unwrap();
    assert!(w.state.tabs[&peek].live.peek);
    assert!(!w.order(&win).contains(&peek));
    assert!(
        !w.state.session_json().contains("peek.com"),
        "a peek is never saved"
    );
    check_invariants(&w.state);
    w.act(Action::PromotePeek {
        window: win.clone(),
    });
    let order = w.order(&win);
    assert_eq!(
        order[order.iter().position(|t| *t == source).unwrap() + 1],
        peek
    );
    assert_eq!(w.active(&win), peek);
    assert!(w.state.windows[&win].chrome.peek.is_none());
    w.act(Action::OpenPeek {
        window: win.clone(),
        url: "again.com".into(),
        source: None,
    });
    w.act(Action::ClosePeek {
        window: win.clone(),
    });
    assert!(w.state.tabs.values().all(|t| !t.live.peek));
    check_invariants(&w.state);
}

#[test]
fn little_ardia_moves_its_page_into_a_main_window() {
    let mut w = World::new();
    let main = w.open();
    let little = w
        .act(Action::OpenWindow {
            kind: WindowKind::LittleArdia,
            profile: None,
            url: Some("link.com".into()),
            frame: None,
        })
        .window
        .unwrap();
    assert!(
        !w.state.session_json().contains("link.com"),
        "Little Ardia isn't saved"
    );
    let page = w.active(&little);
    w.act(Action::PromoteLittleArdia {
        window: little.clone(),
    });
    assert!(!w.state.windows.contains_key(&little));
    assert_eq!(w.state.tabs[&page].window_id, main);
    assert_eq!(w.active(&main), page);
    assert_eq!(w.state.focus_order[0], main);
    check_invariants(&w.state);
}

#[test]
fn little_ardia_switched_to_another_profile_opens_in_ardia_in_that_profile() {
    let mut w = World::new();
    let main = w.open();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .unwrap();
    let little = w
        .act(Action::OpenWindow {
            kind: WindowKind::LittleArdia,
            profile: Some(w.default_profile()),
            url: Some("link.com".into()),
            frame: None,
        })
        .window
        .unwrap();
    let closed_before = w.state.closed.tabs.len();
    w.act(Action::SwitchProfile {
        window: little.clone(),
        profile: work.clone(),
    });
    let page = w.active(&little);
    assert_eq!(w.state.windows[&little].tab_ids, vec![page.clone()]);
    assert_eq!(w.state.tabs[&page].profile_id, work);
    assert_eq!(w.state.tabs[&page].url, "https://link.com");
    assert_eq!(w.state.closed.tabs.len(), closed_before);
    w.act(Action::PromoteLittleArdia {
        window: little.clone(),
    });
    assert!(!w.state.windows.contains_key(&little));
    assert_eq!(w.state.tabs[&page].window_id, main);
    assert_eq!(w.state.windows[&main].profile_id, work);
    assert_eq!(w.active(&main), page);
    assert_eq!(w.state.focus_order[0], main);
    check_invariants(&w.state);
}

#[test]
fn little_ardia_switching_profile_keeps_the_page_as_it_was_and_records_the_tabs_it_hid() {
    let mut w = World::new();
    w.open();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .unwrap();
    let little = w
        .act(Action::OpenWindow {
            kind: WindowKind::LittleArdia,
            profile: None,
            url: Some("link.com".into()),
            frame: None,
        })
        .window
        .unwrap();
    w.act(Action::UpdatePage {
        tab: w.active(&little),
        update: PageUpdate {
            url: Some("data:text/html,<h1>hi there</h1>".into()),
            title: Some("hi there".into()),
            favicon: Some(Some("https://link.com/favicon.ico".into())),
            ..PageUpdate::default()
        },
    });
    let before = w.state.tabs[&w.active(&little)].clone();
    assert_eq!(before.url, "data:text/html,<h1>hi there</h1>");
    let hidden = w
        .act(Action::NewTab {
            window: little.clone(),
            tab: NewTab {
                url: Some("hidden.com".into()),
                background: true,
                ..NewTab::default()
            },
        })
        .tab
        .unwrap();
    let hidden_url = w.state.tabs[&hidden].url.clone();
    let closed_before = w.state.closed.tabs.len();
    w.act(Action::SwitchProfile {
        window: little.clone(),
        profile: work.clone(),
    });
    let page = w.state.tabs[&w.active(&little)].clone();
    assert_eq!(w.state.windows[&little].tab_ids, vec![page.id.clone()]);
    assert_eq!(page.profile_id, work);
    assert_eq!(page.url, before.url);
    assert_eq!(page.title, before.title);
    assert_eq!(page.favicon, before.favicon);
    let recorded: Vec<&str> = w.state.closed.tabs[closed_before..]
        .iter()
        .map(|c| c.tab.url.as_str())
        .collect();
    assert_eq!(recorded, vec![hidden_url.as_str()]);
    check_invariants(&w.state);
}

#[test]
fn little_ardia_opens_the_page_it_shows_in_ardia_not_its_first_tab() {
    let mut w = World::new();
    let main = w.open();
    let little = w
        .act(Action::OpenWindow {
            kind: WindowKind::LittleArdia,
            profile: None,
            url: Some("first.com".into()),
            frame: None,
        })
        .window
        .unwrap();
    let shown = w.open_tab(&little, "shown.com");
    assert_eq!(w.active(&little), shown);
    assert_ne!(w.order(&little)[0], shown);
    w.act(Action::PromoteLittleArdia {
        window: little.clone(),
    });
    assert_eq!(w.state.tabs[&shown].window_id, main);
    assert_eq!(w.active(&main), shown);
    check_invariants(&w.state);
}

#[test]
fn closed_little_ardia_tabs_reopen_in_little_ardia() {
    let mut w = World::new();
    w.open();
    let little = w
        .act(Action::OpenWindow {
            kind: WindowKind::LittleArdia,
            profile: None,
            url: Some("link.com".into()),
            frame: None,
        })
        .window
        .unwrap();
    let page = w.active(&little);
    w.act(Action::CloseTabs {
        tabs: vec![page],
        last_closes_window: false,
    });
    assert!(
        !w.state.windows.contains_key(&little),
        "Little Ardia closes with its page"
    );
    w.act(Action::ReopenClosed { window: None });
    let back = w
        .state
        .windows
        .values()
        .find(|win| win.kind == WindowKind::LittleArdia)
        .expect("reopened in Little Ardia");
    assert_eq!(w.state.tabs[&back.tab_ids[0]].url, "https://link.com");
    check_invariants(&w.state);
}

#[test]
fn incognito_windows_stay_private() {
    let mut w = World::new();
    let main = w.open();
    let private = w
        .act(Action::OpenWindow {
            kind: WindowKind::Incognito,
            profile: None,
            url: Some("secret.com".into()),
            frame: None,
        })
        .window
        .unwrap();
    let window = &w.state.windows[&private];
    assert!(window.profile_id.is_incognito());
    assert_eq!(window.profile_id.incognito_original(), w.default_profile());
    let tab = w.active(&private);
    assert!(matches!(
        w.try_act(Action::SetPin {
            tab: tab.clone(),
            pin: Some(TabPin::TILE)
        }),
        Err(ActionError::Invalid(_))
    ));
    assert!(matches!(
        w.try_act(Action::MoveTab {
            tab: tab.clone(),
            window: main,
            index: 0
        }),
        Err(ActionError::Invalid(_))
    ));
    let profile = w.state.tabs[&tab].profile_id.clone();
    w.act(Action::RecordVisit {
        profile,
        url: "https://secret.com".into(),
        title: "Secret".into(),
        favicon: None,
    });
    assert!(w.state.history.is_empty());
    w.close(&[&tab]);
    assert!(!w.state.session_json().contains("secret.com"));
    assert_eq!(w.state.last_profile_id.as_ref(), Some(&w.default_profile()));
    check_invariants(&w.state);
}

#[test]
fn moving_a_tab_between_windows_closes_the_emptied_one() {
    let mut w = World::new();
    let one = w.open();
    let two = w.open();
    let moving = w.active(&two);
    w.act(Action::Navigate {
        tab: moving.clone(),
        input: "moving.com".into(),
    });
    assert_eq!(
        w.state.tabs[&moving].url, "https://moving.com",
        "a blank tab takes the typed address at once"
    );
    w.act(Action::MoveTab {
        tab: moving.clone(),
        window: one.clone(),
        index: 0,
    });
    assert!(!w.state.windows.contains_key(&two));
    assert_eq!(w.state.tabs[&moving].window_id, one);
    assert_eq!(w.active(&one), moving);
    check_invariants(&w.state);
}

#[test]
fn page_updates_are_cosmetic_unless_the_address_changes() {
    let mut w = World::new();
    let win = w.open();
    let t = w.open_tab(&win, "a.com");
    let title = w.act(Action::UpdatePage {
        tab: t.clone(),
        update: PageUpdate {
            title: Some("A".into()),
            ..PageUpdate::default()
        },
    });
    assert!(title.changes.persists_session());
    assert!(title.changes.cosmetic_only);
    let progress = w.act(Action::UpdatePage {
        tab: t.clone(),
        update: PageUpdate {
            progress: Some(0.5),
            loading: Some(true),
            ..PageUpdate::default()
        },
    });
    assert!(!progress.changes.persists_session());
    assert!(progress.changes.topics.contains(Topics::LIVE));
    assert_eq!(progress.changes.tabs, std::slice::from_ref(&t));
    let moved = w.act(Action::UpdatePage {
        tab: t.clone(),
        update: PageUpdate {
            url: Some("https://b.com".into()),
            ..PageUpdate::default()
        },
    });
    assert!(!moved.changes.cosmetic_only);
    let found = w.act(Action::SetFind {
        tab: t,
        find: Default::default(),
    });
    assert!(!found.changes.persists_session());
}

#[test]
fn failed_actions_leave_the_state_untouched() {
    let mut w = World::new();
    let win = w.open();
    let before = w.state.session_json();
    let ghost = ardia_state::ids::TabId::new("tab-ghost");
    let ghost_window = ardia_state::ids::WindowId::new("w-ghost");
    let failures = [
        Action::ActivateTab { tab: ghost.clone() },
        Action::CloseWindow {
            window: ghost_window.clone(),
        },
        Action::NewTab {
            window: ghost_window,
            tab: NewTab::default(),
        },
        Action::SetZoom {
            tab: w.active(&win),
            zoom: f64::NAN,
        },
        Action::SetZoom {
            tab: w.active(&win),
            zoom: 9.0,
        },
        Action::SplitTabs {
            tabs: vec![w.active(&win), ghost],
            orientation: Orientation::Horizontal,
        },
        Action::SwitchProfile {
            window: win.clone(),
            profile: ardia_state::ids::ProfileId::new("nobody"),
        },
        Action::RestoreClosed {
            id: ardia_state::ids::EntryId::new("ct-none"),
            window: None,
        },
        Action::UndoClear {
            window: win.clone(),
        },
    ];
    for action in failures {
        let shown = format!("{action:?}");
        assert!(w.try_act(action).is_err(), "{shown} should fail");
        assert_eq!(w.state.session_json(), before, "{shown} changed the state");
    }
}

#[test]
fn reducers_are_deterministic_and_saved_sessions_reload_identically() {
    let run = || {
        let mut w = World::new();
        let win = w.open();
        let a = w.open_tab(&win, "a.com");
        let b = w.open_tab(&win, "b.com");
        w.act(Action::SetPin {
            tab: a,
            pin: Some(TabPin::TILE),
        });
        w.act(Action::CreateGroup {
            tabs: vec![b.clone()],
            name: "G".into(),
        });
        let c = w.open_tab(&win, "c.com");
        w.act(Action::SplitTabs {
            tabs: vec![b, c.clone()],
            orientation: Orientation::Vertical,
        });
        w.act(Action::RenameTab {
            tab: c.clone(),
            title: Some("Line\nbreak".into()),
        });
        w.close(&[&c]);
        w.state
    };
    let one = run();
    let two = run();
    assert_eq!(one.session_json(), two.session_json());
    let again = reloaded(&one, common::T0 + 60_000);
    check_invariants(&again);
    let focused = &one.windows[&one.focus_order[0]];
    let shown = focused.active_tab_ids[&focused.profile_id].clone();
    assert_eq!(again.tabs[&shown].last_active_at, common::T0 + 60_000);
    let mut expected = one.clone();
    let tabs = std::sync::Arc::make_mut(&mut expected.tabs);
    let tab = std::sync::Arc::make_mut(tabs.get_mut(&shown).expect("the shown tab"));
    tab.last_active_at = common::T0 + 60_000;
    assert_eq!(again.session_json(), expected.session_json());
}

#[test]
fn closing_a_nested_group_tree_and_reopening_brings_the_tree_back() {
    let mut w = World::new();
    let win = w.open();
    let a = w.open_tab(&win, "a.com");
    let b = w.open_tab(&win, "b.com");
    let c = w.open_tab(&win, "c.com");
    let d = w.open_tab(&win, "d.com");
    let outer = w
        .act(Action::CreateGroup {
            tabs: vec![a, b.clone(), c.clone(), d],
            name: "Outer".into(),
        })
        .group
        .unwrap();
    let inner = w
        .act(Action::CreateGroup {
            tabs: vec![b, c],
            name: "Inner".into(),
        })
        .group
        .unwrap();
    assert_eq!(w.state.groups[&inner].parent_id.as_ref(), Some(&outer));
    w.act(Action::UpdateGroup {
        group: inner,
        patch: ardia_state::actions::GroupPatch {
            collapsed: Some(true),
            ..Default::default()
        },
    });
    w.act(Action::CloseGroup { group: outer });
    assert!(w.state.groups.is_empty());
    assert_eq!(w.state.closed.groups.last().unwrap().nested.len(), 1);
    w.act(Action::ReopenClosed {
        window: Some(win.clone()),
    });
    let root = w
        .state
        .groups
        .values()
        .find(|g| g.parent_id.is_none())
        .expect("a root");
    let child = w
        .state
        .groups
        .values()
        .find(|g| g.parent_id.is_some())
        .expect("a child");
    assert_eq!(child.parent_id.as_ref(), Some(&root.id));
    assert_eq!(
        (root.name.as_str(), child.name.as_str()),
        ("Outer", "Inner")
    );
    assert!(child.collapsed);
    assert_eq!(root.tab_ids.len(), 4);
    assert_eq!(child.tab_ids.len(), 2);
    check_invariants(&w.state);
}

#[test]
fn closing_a_group_that_fills_its_parent_closes_the_parent_too() {
    let mut w = World::new();
    let win = w.open();
    let _a = w.open_tab(&win, "a.com");
    let b = w.open_tab(&win, "b.com");
    let c = w.open_tab(&win, "c.com");
    w.act(Action::CreateGroup {
        tabs: vec![b.clone(), c.clone()],
        name: "Outer".into(),
    });
    let inner = w
        .act(Action::CreateGroup {
            tabs: vec![b, c],
            name: "Inner".into(),
        })
        .group
        .unwrap();
    w.act(Action::CloseGroup { group: inner });
    assert!(w.state.groups.is_empty(), "no empty Outer is left");
    let entry = w.state.closed.groups.last().unwrap();
    assert_eq!(entry.group.name, "Outer");
    w.act(Action::ReopenClosed { window: Some(win) });
    let root = w
        .state
        .groups
        .values()
        .find(|g| g.parent_id.is_none())
        .unwrap();
    let child = w
        .state
        .groups
        .values()
        .find(|g| g.parent_id.is_some())
        .unwrap();
    assert_eq!(
        (root.name.as_str(), child.name.as_str()),
        ("Outer", "Inner")
    );
    assert_eq!(child.tab_ids.len(), 2);
    check_invariants(&w.state);
}

#[test]
fn deleting_a_profile_forgets_everything_it_closed() {
    let mut w = World::new();
    let home = w.open();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .unwrap();
    let mixed = w.open();
    w.open_tab(&mixed, "personal.com");
    w.act(Action::SwitchProfile {
        window: mixed.clone(),
        profile: work.clone(),
    });
    let first = w.active(&mixed);
    w.act(Action::Navigate {
        tab: first,
        input: "work-one.com".into(),
    });
    let second = w.open_tab(&mixed, "work-two.com");
    w.act(Action::CreateGroup {
        tabs: vec![second],
        name: "W".into(),
    });
    w.act(Action::RecordVisit {
        profile: work.clone(),
        url: "https://work-one.com/".into(),
        title: "One".into(),
        favicon: None,
    });
    w.act(Action::CloseWindow { window: mixed });
    let closed = w.state.closed.windows.last().unwrap().clone();
    assert!(closed.tabs.iter().any(|t| t.snapshot.profile_id == work));
    w.act(Action::SwitchProfile {
        window: home.clone(),
        profile: work.clone(),
    });
    let gone = w.open_tab(&home, "gone.com");
    w.close(&[&gone]);
    w.act(Action::DeleteProfile {
        profile: work.clone(),
    });
    assert!(w.state.closed.tabs.iter().all(|c| c.tab.profile_id != work));
    let kept = w
        .state
        .closed
        .windows
        .last()
        .expect("the personal tabs stay reopenable");
    assert!(kept.tabs.iter().all(|t| t.snapshot.profile_id != work));
    assert!(
        kept.groups
            .iter()
            .all(|g| g.tab_indexes.iter().all(|i| *i < kept.tabs.len()))
    );
    assert!(
        w.state.history.is_empty(),
        "a deleted profile's history goes with it"
    );
    assert!(
        w.state
            .persisted
            .orphaned_profile_data
            .iter()
            .any(|e| e == work.as_str())
    );
    w.act(Action::ReopenClosed { window: None });
    assert!(
        w.state
            .tabs
            .values()
            .all(|t| t.profile_id != work && !t.url.contains("work-"))
    );
    check_invariants(&w.state);
}

#[test]
fn keeping_top_apps_running_switches_away_instead_of_unloading() {
    for keep in [true, false] {
        let mut w = World::new();
        let win = w.open();
        let app = w.open_tab(&win, "app.com");
        let other = w.open_tab(&win, "other.com");
        w.act(Action::SetPin {
            tab: app.clone(),
            pin: Some(TabPin::TILE),
        });
        w.act(Action::UpdatePage {
            tab: app.clone(),
            update: PageUpdate {
                url: Some("https://app.com/inbox".into()),
                ..PageUpdate::default()
            },
        });
        w.act(Action::UpdateSettings {
            patch: SettingsPatch::new().set("keepTopAppsRunning", keep),
            from_sync: false,
        });
        w.act(Action::ActivateTab { tab: app.clone() });
        let closed = w.state.closed.tabs.len();
        w.close(&[&app]);
        assert_eq!(w.active(&win), other, "the regular tab comes forward");
        assert_eq!(w.state.tabs[&app].page.kind == PageKind::Asleep, !keep);
        assert_eq!(w.state.closed.tabs.len(), closed + usize::from(!keep));
        check_invariants(&w.state);
    }
}

#[test]
fn a_peek_ends_with_its_source_page_but_survives_a_fragment_change() {
    let mut w = World::new();
    let win = w.open();
    let a = w.open_tab(&win, "a.com");
    let b = w.open_tab(&win, "b.com");
    w.act(Action::ActivateTab { tab: a.clone() });
    let peek = w
        .act(Action::OpenPeek {
            window: win.clone(),
            url: "peek.com".into(),
            source: None,
        })
        .tab
        .unwrap();
    assert!(w.state.shown_peek(win.as_str()).is_some());
    w.act(Action::ActivateTab { tab: b });
    assert!(
        w.state.shown_peek(win.as_str()).is_none(),
        "a peek shows with its own tab only"
    );
    w.act(Action::UpdatePage {
        tab: a.clone(),
        update: PageUpdate {
            url: Some("https://a.com#section".into()),
            ..PageUpdate::default()
        },
    });
    assert!(w.state.tabs.contains_key(&peek));
    w.act(Action::UpdatePage {
        tab: peek.clone(),
        update: PageUpdate {
            url: Some("https://peek.com/next".into()),
            ..PageUpdate::default()
        },
    });
    assert!(
        w.state.tabs.contains_key(&peek),
        "the peek may browse on its own"
    );
    w.act(Action::UpdatePage {
        tab: a.clone(),
        update: PageUpdate {
            url: Some("https://a.com/elsewhere".into()),
            ..PageUpdate::default()
        },
    });
    assert!(!w.state.tabs.contains_key(&peek));
    w.act(Action::ActivateTab { tab: a.clone() });
    let again = w
        .act(Action::OpenPeek {
            window: win.clone(),
            url: "peek.com".into(),
            source: None,
        })
        .tab
        .unwrap();
    w.close(&[&a]);
    assert!(!w.state.tabs.contains_key(&again));
    assert!(w.state.windows[&win].chrome.peek.is_none());
    assert!(matches!(
        w.try_act(Action::OpenPeek {
            window: win.clone(),
            url: "x.com".into(),
            source: Some(ardia_state::ids::TabId::new("tab-elsewhere")),
        }),
        Err(ActionError::Invalid(_))
    ));
    check_invariants(&w.state);
}

#[test]
fn the_last_window_reopens_from_the_dock_unless_launch_skips_restoring() {
    let mut w = World::new();
    let win = w.open();
    let only = w.active(&win);
    w.act(Action::Navigate {
        tab: only,
        input: "kept.com".into(),
    });
    w.act(Action::CloseWindow { window: win });
    assert!(w.state.closed.windows.last().unwrap().last_window);
    let mut skipped = w.state.to_session_value();
    skipped["settings"]["restoreSession"] = serde_json::json!(false);
    let (data, _) = ardia_state::persistence::session::session_from_doc(
        skipped.as_object().unwrap().clone(),
        ardia_state::persistence::session::LoadOptions::default(),
    );
    let mut fresh = World::from_state(ardia_state::state::BrowserState::from_session(data, w.now));
    assert!(fresh.state.closed.windows.iter().all(|c| !c.last_window));
    fresh.act(Action::OpenLastWindowOrNew);
    let opened = fresh.state.window_order[0].clone();
    assert_eq!(
        fresh.urls(&opened),
        [""],
        "a launch without restoring starts fresh"
    );
    w.act(Action::OpenLastWindowOrNew);
    let back = w.state.window_order[0].clone();
    assert_eq!(w.urls(&back), ["https://kept.com"]);
    let focused = w.act(Action::OpenLastWindowOrNew).window.unwrap();
    assert_eq!(focused, back, "with a window open it is just focused");
    check_invariants(&w.state);
}

#[test]
fn a_saved_group_cycle_neither_hangs_nor_survives_loading() {
    let mut w = World::new();
    let win = w.open();
    let a = w.open_tab(&win, "a.com");
    let b = w.open_tab(&win, "b.com");
    let one = w
        .act(Action::CreateGroup {
            tabs: vec![a.clone(), b.clone()],
            name: "One".into(),
        })
        .group
        .unwrap();
    let two = w
        .act(Action::CreateGroup {
            tabs: vec![a, b],
            name: "Two".into(),
        })
        .group
        .unwrap();
    let mut doc = w.state.to_session_value();
    for group in doc["groups"].as_array_mut().unwrap() {
        let parent = if group["id"] == serde_json::json!(one.as_str()) {
            two.as_str()
        } else {
            one.as_str()
        };
        group["parentId"] = serde_json::json!(parent);
    }
    let (data, _) = ardia_state::persistence::session::session_from_doc(
        doc.as_object().unwrap().clone(),
        ardia_state::persistence::session::LoadOptions::default(),
    );
    let mut looped = World::from_state(ardia_state::state::BrowserState::from_session(data, w.now));
    check_invariants(&looped.state);
    let any = looped.state.groups.keys().next().cloned().unwrap();
    looped.act(Action::CloseGroup { group: any });
    check_invariants(&looped.state);
}

#[test]
fn only_a_shown_page_holds_its_window_full_screen() {
    let mut w = World::new();
    let win = w.open();
    let video = w.open_tab(&win, "video.com");
    assert!(w.state.fullscreen_tab(win.as_str()).is_none());
    w.act(Action::UpdatePage {
        tab: video.clone(),
        update: PageUpdate {
            fullscreen: Some(true),
            ..PageUpdate::default()
        },
    });
    assert_eq!(
        w.state.fullscreen_tab(win.as_str()).map(|t| t.id.clone()),
        Some(video.clone())
    );
    let other = w.open_tab(&win, "other.com");
    assert_eq!(w.active(&win), other);
    assert!(w.state.fullscreen_tab(win.as_str()).is_none());
    w.act(Action::UpdatePage {
        tab: video.clone(),
        update: PageUpdate {
            fullscreen: Some(false),
            ..PageUpdate::default()
        },
    });
    assert!(!w.state.tabs[&video].live.fullscreen);
}

fn world_with_running_top_app(keep: bool) -> (World, WindowId, TabId) {
    let mut w = World::new();
    let win = w.open();
    let app = w.open_tab(&win, "app.com");
    w.act(Action::SetPin {
        tab: app.clone(),
        pin: Some(TabPin::TILE),
    });
    w.act(Action::UpdatePage {
        tab: app.clone(),
        update: PageUpdate {
            url: Some("https://app.com/inbox".into()),
            ..PageUpdate::default()
        },
    });
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("keepTopAppsRunning", keep),
        from_sync: false,
    });
    (w, win, app)
}

fn blank_of(w: &World, win: &WindowId) -> TabId {
    w.order(win)
        .into_iter()
        .find(|t| w.state.tabs[t].url.is_empty())
        .unwrap()
}

#[test]
fn closing_a_tab_never_lands_on_a_kept_top_app() {
    for keep in [true, false] {
        let (mut w, win, app) = world_with_running_top_app(keep);
        let blank = blank_of(&w, &win);
        let page = w.open_tab(&win, "page.com");
        w.close(&[&blank]);
        w.act(Action::ActivateTab { tab: page.clone() });
        assert!(w.state.tabs[&app].page.has_page());
        w.close(&[&page]);
        let active = w.active(&win);
        if keep {
            assert_ne!(active, app, "a kept Top App is never the successor");
            assert_eq!(w.active_url(&win), "", "a fresh card comes forward instead");
        } else {
            assert_eq!(active, app);
        }
        check_invariants(&w.state);
    }
}

#[test]
fn closing_the_empty_card_beside_kept_top_apps_closes_the_window() {
    for keep in [true, false] {
        let (mut w, win, app) = world_with_running_top_app(keep);
        let blank = blank_of(&w, &win);
        w.act(Action::ActivateTab { tab: blank.clone() });
        w.act(Action::CloseTabs {
            tabs: vec![blank],
            last_closes_window: true,
        });
        assert_eq!(w.state.windows.contains_key(&win), !keep);
        if !keep {
            assert_eq!(w.active(&win), app);
        }
        check_invariants(&w.state);
    }
}

#[test]
fn closing_a_real_page_beside_kept_top_apps_keeps_the_window() {
    let (mut w, win, _) = world_with_running_top_app(true);
    let blank = blank_of(&w, &win);
    let page = w.open_tab(&win, "page.com");
    w.close(&[&blank]);
    w.act(Action::ActivateTab { tab: page.clone() });
    w.act(Action::CloseTabs {
        tabs: vec![page],
        last_closes_window: true,
    });
    assert!(w.state.windows.contains_key(&win));
    assert_eq!(w.active_url(&win), "");
    check_invariants(&w.state);
}

#[test]
fn unloading_a_kept_top_app_closes_its_page_even_with_top_apps_kept() {
    let (mut w, win, app) = world_with_running_top_app(true);
    let other = w.open_tab(&win, "other.com");
    w.act(Action::ActivateTab { tab: other.clone() });
    assert!(w.state.tabs[&app].page.has_page());
    let closed = w.state.closed.tabs.len();
    w.act(Action::UnloadTopApp { tab: app.clone() });
    assert_eq!(w.state.tabs[&app].page.kind, PageKind::Asleep);
    assert!(w.state.tabs[&app].is_pinned(), "the tile stays");
    assert_eq!(w.state.closed.tabs.len(), closed + 1);
    assert_eq!(w.active(&win), other);
    check_invariants(&w.state);
}

#[test]
fn forgetting_pages_leaves_loaded_tabs_idle_and_others_alone() {
    let mut w = World::new();
    let win = w.open();
    let loaded = w.open_tab(&win, "loaded.com");
    let asleep = w.open_tab(&win, "asleep.com");
    let shown = w.open_tab(&win, "shown.com");
    w.act(Action::SleepTabs {
        tabs: vec![asleep.clone()],
    });
    assert_eq!(w.state.tabs[&loaded].page.kind, PageKind::Loaded);
    w.act(Action::ForgetPages {
        tabs: vec![loaded.clone(), asleep.clone()],
    });
    assert_eq!(w.state.tabs[&loaded].page.kind, PageKind::Idle);
    assert_eq!(w.state.tabs[&asleep].page.kind, PageKind::Asleep);
    assert_eq!(w.active(&win), shown);
    check_invariants(&w.state);
}

#[test]
fn next_tab_and_numbered_tabs_count_a_split_as_one_row() {
    let mut w = World::new();
    let win = w.open();
    let first = w.order(&win)[0].clone();
    let a = w.open_tab(&win, "a.com");
    let b = w.open_tab(&win, "b.com");
    let c = w.open_tab(&win, "c.com");
    w.act(Action::SplitTabs {
        tabs: vec![a.clone(), b.clone()],
        orientation: Orientation::Horizontal,
    });
    w.act(Action::ActivateTab { tab: first });
    w.act(Action::CycleTab {
        window: win.clone(),
        delta: 1,
    });
    let in_split = w.active(&win);
    assert!(in_split == a || in_split == b);
    w.act(Action::CycleTab {
        window: win.clone(),
        delta: 1,
    });
    assert_eq!(w.active(&win), c, "the split is one stop");
    w.act(Action::SelectTabAt {
        window: win.clone(),
        index: Some(2),
    });
    assert_eq!(
        w.active(&win),
        c,
        "the third row is the tab after the split"
    );
    check_invariants(&w.state);
}

#[test]
fn next_tab_stops_on_the_newest_pane_of_a_split_even_a_sleeping_one() {
    let mut w = World::new();
    let win = w.open();
    let first = w.order(&win)[0].clone();
    let a = w.open_tab(&win, "a.com");
    let b = w.open_tab(&win, "b.com");
    w.act(Action::SplitTabs {
        tabs: vec![a.clone(), b.clone()],
        orientation: Orientation::Horizontal,
    });
    w.act(Action::ActivateTab { tab: a.clone() });
    w.act(Action::ActivateTab { tab: b.clone() });
    w.act(Action::ActivateTab { tab: first });
    w.act(Action::SleepTabs {
        tabs: vec![b.clone()],
    });
    assert!(w.state.tabs[&b].page.is_asleep());
    assert!(!w.state.tabs[&a].page.is_asleep());
    w.act(Action::CycleTab {
        window: win.clone(),
        delta: 1,
    });
    assert_eq!(
        w.active(&win),
        b,
        "the newest pane is the stop, as a click on the row would pick"
    );
    check_invariants(&w.state);
}

#[test]
fn a_tile_split_with_a_regular_tab_keeps_two_shortcut_stops() {
    let mut w = World::new();
    let win = w.open();
    let tile = w.open_tab(&win, "tile.com");
    let regular = w.open_tab(&win, "regular.com");
    let other = w.open_tab(&win, "other.com");
    w.act(Action::SetPin {
        tab: tile.clone(),
        pin: Some(TabPin::TILE),
    });
    w.act(Action::SplitTabs {
        tabs: vec![tile.clone(), regular.clone()],
        orientation: Orientation::Horizontal,
    });
    let rows = w.order(&win).len();
    let mut picked = Vec::new();
    for index in 0..rows {
        w.act(Action::SelectTabAt {
            window: win.clone(),
            index: Some(index),
        });
        let active = w.active(&win);
        if !picked.contains(&active) {
            picked.push(active);
        }
    }
    assert_eq!(picked.len(), rows, "every sidebar entry is its own stop");
    let mut cycled = Vec::new();
    for _ in 0..rows {
        w.act(Action::CycleTab {
            window: win.clone(),
            delta: 1,
        });
        let active = w.active(&win);
        if !cycled.contains(&active) {
            cycled.push(active);
        }
    }
    assert_eq!(cycled.len(), rows);
    assert!(cycled.contains(&tile) && cycled.contains(&regular) && cycled.contains(&other));
    check_invariants(&w.state);
}

#[test]
fn next_tab_stops_on_a_split_whose_panes_both_sleep() {
    let mut w = World::new();
    let win = w.open();
    let first = w.order(&win)[0].clone();
    let a = w.open_tab(&win, "a.com");
    let b = w.open_tab(&win, "b.com");
    let c = w.open_tab(&win, "c.com");
    w.act(Action::SplitTabs {
        tabs: vec![a.clone(), b.clone()],
        orientation: Orientation::Horizontal,
    });
    w.act(Action::ActivateTab { tab: a.clone() });
    w.act(Action::ActivateTab { tab: b.clone() });
    w.act(Action::ActivateTab { tab: first });
    w.act(Action::SleepTabs {
        tabs: vec![a.clone(), b.clone()],
    });
    assert!(w.state.tabs[&a].page.is_asleep() && w.state.tabs[&b].page.is_asleep());
    w.act(Action::CycleTab {
        window: win.clone(),
        delta: 1,
    });
    assert_eq!(
        w.active(&win),
        b,
        "a split with no awake pane is still a stop"
    );
    assert_ne!(w.active(&win), c);
    check_invariants(&w.state);
}

#[test]
fn next_tab_stops_on_a_sleeping_tab() {
    let mut w = World::new();
    let win = w.open();
    let first = w.order(&win)[0].clone();
    let a = w.open_tab(&win, "a.com");
    w.open_tab(&win, "b.com");
    w.act(Action::ActivateTab { tab: first });
    w.act(Action::SleepTabs {
        tabs: vec![a.clone()],
    });
    let onto_sleeping = w.act(Action::CycleTab {
        window: win.clone(),
        delta: 1,
    });
    assert_eq!(
        w.active(&win),
        a,
        "a sleeping tab is a stop, as in its sidebar row"
    );
    assert_eq!(onto_sleeping.counts, [("tab_steps_to_unloaded", 1)]);
    let onto_awake = w.act(Action::CycleTab {
        window: win.clone(),
        delta: 1,
    });
    assert!(onto_awake.counts.is_empty());
    check_invariants(&w.state);
}

fn collapsed_group_world() -> (World, WindowId, [TabId; 5], ardia_state::GroupId) {
    let mut w = World::new();
    let win = w.open();
    let first = w.order(&win)[0].clone();
    let a = w.open_tab(&win, "a.com");
    let b = w.open_tab(&win, "b.com");
    let c = w.open_tab(&win, "c.com");
    let d = w.open_tab(&win, "d.com");
    let group = w
        .act(Action::CreateGroup {
            tabs: vec![b.clone(), c.clone()],
            name: "G".into(),
        })
        .group
        .unwrap();
    w.act(Action::UpdateGroup {
        group: group.clone(),
        patch: ardia_state::actions::GroupPatch {
            collapsed: Some(true),
            ..Default::default()
        },
    });
    w.act(Action::ActivateTab { tab: first.clone() });
    (w, win, [first, a, b, c, d], group)
}

#[test]
fn next_tab_stops_once_on_a_collapsed_group() {
    let (mut w, win, [first, a, _b, c, d], _) = collapsed_group_world();
    let mut visited = Vec::new();
    for _ in 0..4 {
        w.act(Action::CycleTab {
            window: win.clone(),
            delta: 1,
        });
        visited.push(w.active(&win));
    }
    assert_eq!(
        visited,
        [a, c.clone(), d, first],
        "the collapsed group is one stop, on its newest tab"
    );
    w.act(Action::ActivateTab { tab: c.clone() });
    w.act(Action::CycleTab {
        window: win.clone(),
        delta: -1,
    });
    w.act(Action::CycleTab {
        window: win.clone(),
        delta: 1,
    });
    assert_eq!(w.active(&win), c);
    check_invariants(&w.state);
}

#[test]
fn next_tab_inside_a_collapsed_group_leaves_the_group() {
    let (mut w, win, [_first, _a, b, _c, d], _) = collapsed_group_world();
    w.act(Action::ActivateTab { tab: b });
    w.act(Action::CycleTab {
        window: win.clone(),
        delta: 1,
    });
    assert_eq!(w.active(&win), d, "the active member stands for its group");
    check_invariants(&w.state);
}

fn live_folder_world() -> (World, WindowId, [TabId; 4]) {
    let mut w = World::new();
    let win = w.open();
    let first = w.order(&win)[0].clone();
    let a = w.open_tab(&win, "a.com");
    let hidden = w.open_tab(&win, "live.com");
    let b = w.open_tab(&win, "b.com");
    w.act(Action::SetTabLiveItem {
        tab: hidden.clone(),
        live_item: Some(ardia_state::model::LiveItem {
            folder_id: "f".into(),
            item_id: "i".into(),
            completed: false,
        }),
        home: None,
    });
    w.act(Action::ActivateTab { tab: first.clone() });
    (w, win, [first, a, hidden, b])
}

#[test]
fn numbered_shortcuts_skip_live_folder_tabs_the_list_hides() {
    let (mut w, win, [_first, _a, _hidden, b]) = live_folder_world();
    w.act(Action::SelectTabAt {
        window: win.clone(),
        index: Some(2),
    });
    assert_eq!(
        w.active(&win),
        b,
        "the third row is b, not the hidden live tab"
    );
    check_invariants(&w.state);
}

#[test]
fn next_tab_skips_live_folder_tabs_and_steps_in_from_one() {
    let (mut w, win, [first, a, hidden, b]) = live_folder_world();
    w.act(Action::ActivateTab { tab: a });
    w.act(Action::CycleTab {
        window: win.clone(),
        delta: 1,
    });
    assert_eq!(w.active(&win), b);
    w.act(Action::ActivateTab {
        tab: hidden.clone(),
    });
    w.act(Action::CycleTab {
        window: win.clone(),
        delta: 1,
    });
    assert_eq!(
        w.active(&win),
        first,
        "from a hidden tab Next Tab starts at the top"
    );
    w.act(Action::ActivateTab { tab: hidden });
    w.act(Action::CycleTab {
        window: win.clone(),
        delta: -1,
    });
    assert_eq!(w.active(&win), b, "and Previous Tab at the bottom");
    check_invariants(&w.state);
}

#[test]
fn a_session_shown_inside_a_collapsed_group_keeps_its_row_after_switching_away() {
    let mut w = World::new();
    let win = w.open();
    let a = w.open_tab(&win, "a.com");
    let b = w.open_tab(&win, "b.com");
    let c = w.open_tab(&win, "c.com");
    let group = w
        .act(Action::CreateGroup {
            tabs: vec![a.clone(), b],
            name: "G".into(),
        })
        .group
        .unwrap();
    w.act(Action::ActivateTab { tab: a.clone() });
    let mut doc = w.state.to_session_value();
    for g in doc["groups"].as_array_mut().unwrap() {
        g["collapsed"] = serde_json::json!(true);
        g.as_object_mut().unwrap().remove("shownTabIds");
    }
    let (data, _) = ardia_state::persistence::session::session_from_doc(
        doc.as_object().unwrap().clone(),
        ardia_state::persistence::session::LoadOptions::default(),
    );
    let mut loaded = World::from_state(ardia_state::state::BrowserState::from_session(data, w.now));
    assert_eq!(loaded.active(&win), a);
    let shown = |w: &World| {
        w.state.groups[&group]
            .shown_tab_ids
            .clone()
            .unwrap_or_default()
    };
    assert_eq!(
        shown(&loaded),
        std::slice::from_ref(&a),
        "the restored tab is shown"
    );
    loaded.act(Action::ActivateTab { tab: c });
    assert_eq!(shown(&loaded), [a], "its row stays after switching away");
    check_invariants(&loaded.state);
}

fn counted(out: &ardia_state::actions::Outcome, field: &str) -> u64 {
    out.counts
        .iter()
        .filter(|(name, _)| *name == field)
        .map(|(_, n)| n)
        .sum()
}

#[test]
fn closing_the_front_tab_onto_a_sleeping_one_is_counted_once() {
    let mut w = World::new();
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("afterClosingTab", AfterClosingTab::TabBelow),
        from_sync: false,
    });
    let win = w.open();
    let a = w.open_tab(&win, "a.com");
    let b = w.open_tab(&win, "b.com");
    w.act(Action::ActivateTab { tab: b.clone() });
    w.act(Action::ActivateTab { tab: a.clone() });
    w.act(Action::SleepTabs {
        tabs: vec![b.clone()],
    });
    assert!(w.state.tabs[&b].page.is_asleep());
    let out = w.close(&[&a]);
    assert_eq!(w.active(&win), b);
    assert_eq!(counted(&out, "closes_woke_sleeping_tab"), 1);
    let c = w.open_tab(&win, "c.com");
    w.act(Action::ActivateTab { tab: c.clone() });
    w.act(Action::ActivateTab { tab: b.clone() });
    let out = w.close(&[&b]);
    assert_eq!(w.active(&win), c);
    assert_eq!(
        counted(&out, "closes_woke_sleeping_tab"),
        0,
        "the next tab was awake"
    );
}

#[test]
fn closing_a_shown_top_app_that_keeps_running_is_counted() {
    for keep in [true, false] {
        let (mut w, win, app) = world_with_running_top_app(keep);
        w.open_tab(&win, "other.com");
        w.act(Action::ActivateTab { tab: app.clone() });
        let out = w.close(&[&app]);
        assert_eq!(
            counted(&out, "top_app_closes_kept_running"),
            u64::from(keep)
        );
    }
}

#[test]
fn closing_the_empty_card_beside_kept_top_apps_counts_the_window_it_closes() {
    for keep in [true, false] {
        let (mut w, win, _) = world_with_running_top_app(keep);
        let blank = blank_of(&w, &win);
        w.act(Action::ActivateTab { tab: blank.clone() });
        let out = w.act(Action::CloseTabs {
            tabs: vec![blank],
            last_closes_window: true,
        });
        assert_eq!(w.state.windows.contains_key(&win), !keep);
        assert_eq!(
            counted(&out, "top_app_windows_closed_from_new_tab"),
            u64::from(keep)
        );
    }
}

#[test]
fn tabs_at_the_default_page_zoom_follow_it_and_zoomed_sites_keep_theirs() {
    let mut w = World::new();
    let win = w.open();
    let plain = w.open_tab(&win, "plain.com");
    let zoomed = w.open_tab(&win, "zoomed.com");
    let closed_plain = w.open_tab(&win, "closed-plain.com");
    let closed_zoomed = w.open_tab(&win, "closed-zoomed.com");
    w.act(Action::SetZoom {
        tab: zoomed.clone(),
        zoom: 1.5,
    });
    w.act(Action::SetZoom {
        tab: closed_zoomed.clone(),
        zoom: 1.5,
    });
    w.act(Action::CloseTabs {
        tabs: vec![closed_plain, closed_zoomed],
        last_closes_window: false,
    });
    let closed_zooms = |w: &World| {
        let mut zooms: Vec<f64> = w.state.closed.snapshots().map(|t| t.zoom).collect();
        zooms.sort_by(f64::total_cmp);
        zooms
    };
    assert_eq!(closed_zooms(&w), [1.0, 1.5]);
    let zoom_of = |w: &World, tab: &TabId| w.state.tab(tab.as_str()).unwrap().zoom;
    let set_default = |w: &mut World, zoom: f64| {
        w.act(Action::UpdateSettings {
            patch: SettingsPatch::new().set("defaultPageZoom", zoom),
            from_sync: false,
        })
    };
    let changed = set_default(&mut w, 1.25);
    assert!(changed.changes.persists_session());
    assert_eq!(zoom_of(&w, &plain), 1.25);
    assert_eq!(zoom_of(&w, &zoomed), 1.5);
    assert_eq!(
        closed_zooms(&w),
        [1.25, 1.5],
        "closed tabs reopen at the new default"
    );
    let fresh = w.open_tab(&win, "fresh.com");
    assert_eq!(
        zoom_of(&w, &fresh),
        1.25,
        "a new tab starts at the default, not 100%"
    );
    set_default(&mut w, 0.67);
    assert_eq!(zoom_of(&w, &plain), 2.0 / 3.0);
    assert_eq!(zoom_of(&w, &zoomed), 1.5);
    set_default(&mut w, 1.0);
    assert_eq!(zoom_of(&w, &plain), 1.0);
    set_default(&mut w, 3.0);
    assert_eq!(w.state.settings.default_page_zoom, 1.0);
    assert_eq!(zoom_of(&w, &plain), 1.0);
    check_invariants(&w.state);
}

#[test]
fn a_pin_parked_at_the_old_default_page_zoom_comes_back_at_the_new_one() {
    let mut w = World::new();
    let win = w.open();
    let plain = w.open_tab(&win, "plain-pin.com");
    let zoomed = w.open_tab(&win, "zoomed-pin.com");
    for tab in [&plain, &zoomed] {
        w.act(Action::SetPin {
            tab: tab.clone(),
            pin: Some(TabPin::TILE),
        });
    }
    w.act(Action::SetZoom {
        tab: zoomed,
        zoom: 1.5,
    });
    w.act(Action::CloseWindow { window: win });
    let profile = w.default_profile();
    let parked_zooms = |w: &World| {
        let mut zooms: Vec<f64> = w.state.persisted.parked_pins[&profile]
            .tabs
            .iter()
            .map(|parked| parked.snapshot.zoom)
            .collect();
        zooms.sort_by(f64::total_cmp);
        zooms
    };
    assert_eq!(parked_zooms(&w), [1.0, 1.5]);
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("defaultPageZoom", 1.25),
        from_sync: false,
    });
    assert_eq!(parked_zooms(&w), [1.25, 1.5]);
    check_invariants(&w.state);
}
