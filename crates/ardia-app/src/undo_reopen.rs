use std::time::{Duration, Instant};

use ardia_state::actions::{Action, Reopened};
use ardia_state::arrangement::Arrangement;
use ardia_state::closed::ClosedEntry;
use ardia_state::tabs::is_new_tab_url;
use ardia_state::windows::WindowKind;
use ardia_state::{BrowserState, EntryId, TabId, WindowId};
use ardia_ui::primitives::text_editing::{FieldEditState, focused_field};

use crate::coordinator::AppCoordinator;

pub fn front_window_edits_text(state: &BrowserState, field_is_idle: bool) -> bool {
    let Some(front) = state
        .focus_order
        .first()
        .and_then(|id| state.window(id.as_str()))
    else {
        return false;
    };
    if !front.kind.has_tabs() {
        return true;
    }
    let tab = state.active_tab(front.id.as_str());
    let idle_new_tab_box = field_is_idle && tab.is_some_and(|t| is_new_tab_url(&t.url));
    tab.is_some_and(|t| t.live.find.open) || (front.chrome.command_bar.open && !idle_new_tab_box)
}

fn focused_field_is_idle(has_step: fn(&FieldEditState) -> bool) -> bool {
    focused_field().is_some_and(|field| !field.has_text && !has_step(&field))
}

pub fn history_key_acts_on_tabs(
    state: &BrowserState,
    page_edits_text: bool,
    field_is_idle: bool,
    has_step: bool,
) -> bool {
    state.settings.undo_reopens_closed_tab
        && has_step
        && !page_edits_text
        && !front_window_edits_text(state, field_is_idle)
        && crate::menu_bridge::focused_window(state).is_some()
}

const REMEMBERED_MOVES: usize = 50;
const ONE_GESTURE: Duration = Duration::from_millis(100);

pub struct SidebarMove {
    before: Arrangement,
    after: Arrangement,
    newest_closed: Option<EntryId>,
    at: Instant,
}

enum Redoable {
    Close(Reopened),
    Move(SidebarMove),
}

#[derive(Default)]
pub struct KeyHistory {
    moves: Vec<SidebarMove>,
    redo: Vec<Redoable>,
}

impl KeyHistory {
    fn record(&mut self, before: Arrangement, state: &BrowserState, at: Instant) {
        let Some(after) = before.current(state) else {
            return;
        };
        if after == before || !after.same_tabs(&before) {
            return;
        }
        self.redo.clear();
        let newest_closed = newest_closed_id(state, &before);
        if let Some(last) = self.moves.last_mut()
            && at.duration_since(last.at) < ONE_GESTURE
            && last.after == before
        {
            last.after = after;
            last.at = at;
            return;
        }
        if self.moves.len() == REMEMBERED_MOVES {
            self.moves.remove(0);
        }
        self.moves.push(SidebarMove {
            before,
            after,
            newest_closed,
            at,
        });
    }

    fn next_move_back(&self, state: &BrowserState) -> Option<Action> {
        let last = self.moves.last()?;
        if newest_closed_id(state, &last.after) != last.newest_closed {
            return None;
        }
        step_between(state, &last.after, &last.before)
    }

    fn next_redo(&mut self, state: &BrowserState) -> Option<Action> {
        while let Some(last) = self.redo.last() {
            let next = match last {
                Redoable::Close(reopened) => close_again(state, reopened),
                Redoable::Move(moved) => step_between(state, &moved.before, &moved.after),
            };
            if next.is_some() {
                return next;
            }
            self.redo.pop();
        }
        None
    }

    fn forget_redo_after(&mut self, state: &BrowserState, action: &Action) {
        if asks_to_close(action) && self.next_redo(state).as_ref() != Some(action) {
            self.redo.clear();
        }
    }

    fn moved_back(&mut self) {
        if let Some(moved) = self.moves.pop() {
            self.redo.push(Redoable::Move(moved));
        }
    }

    fn moved_again(&mut self, state: &BrowserState) {
        match self.redo.pop() {
            Some(Redoable::Move(mut moved)) => {
                moved.newest_closed = newest_closed_id(state, &moved.after);
                moved.at = Instant::now() - ONE_GESTURE;
                self.moves.push(moved);
            }
            other => self.redo.extend(other),
        }
    }

    fn reopened(&mut self, closed_tab: Option<&TabId>, reopened: Reopened) {
        if let (Some(old), Reopened::Tab(new)) = (closed_tab, &reopened) {
            let redo = self.redo.iter_mut().filter_map(|step| match step {
                Redoable::Move(moved) => Some(moved),
                Redoable::Close(_) => None,
            });
            for moved in self.moves.iter_mut().chain(redo) {
                moved.before.rename_tab(old, new);
                moved.after.rename_tab(old, new);
            }
        }
        self.redo.push(Redoable::Close(reopened));
    }
}

fn in_window(step: &Action, window: Option<&WindowId>) -> bool {
    match step {
        Action::Rearrange { from, .. } => Some(&from.window) == window,
        _ => true,
    }
}

fn step_between(state: &BrowserState, from: &Arrangement, to: &Arrangement) -> Option<Action> {
    (from.current(state).as_ref() == Some(from)).then(|| Action::Rearrange {
        from: Box::new(from.clone()),
        to: Box::new(to.clone()),
    })
}

fn newest_closed_id(state: &BrowserState, arrangement: &Arrangement) -> Option<EntryId> {
    state
        .newest_closed(Some(&arrangement.window))
        .map(|entry| entry.id().clone())
}

fn close_again(state: &BrowserState, reopened: &Reopened) -> Option<Action> {
    match reopened {
        Reopened::Tab(tab) => {
            let open = state.tabs.get(tab)?;
            let window = &open.window_id;
            if open.page.is_asleep()
                && state.in_pinned_container(tab.as_str())
                && state.active_tab(window.as_str()).map(|t| &t.id) != Some(tab)
            {
                return None;
            }
            if state.window(window.as_str())?.kind == WindowKind::LittleArdia {
                return Some(Action::CloseWindow {
                    window: window.clone(),
                });
            }
            Some(Action::CloseTabs {
                tabs: vec![tab.clone()],
                last_closes_window: !crate::close_warnings::leaves_empty_window(state, tab),
            })
        }
        Reopened::Window(window) => {
            state.window(window.as_str())?;
            Some(Action::CloseWindow {
                window: window.clone(),
            })
        }
        Reopened::Group(group) => {
            state.groups.get(group)?;
            Some(Action::CloseGroup {
                group: group.clone(),
            })
        }
    }
}

fn asks_to_close(action: &Action) -> bool {
    matches!(
        action,
        Action::CloseTabs { .. }
            | Action::CloseWindow { .. }
            | Action::CloseGroup { .. }
            | Action::DeleteGroup { .. }
            | Action::ClearUnpinned { .. }
            | Action::CloseDuplicateTabs { .. }
            | Action::UnloadTopApp { .. }
            | Action::RemoveClosedPin { .. }
    )
}

#[cfg(target_os = "macos")]
pub fn key_responder_edits_text() -> bool {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send, sel};

    unsafe {
        let app: Option<Retained<AnyObject>> = msg_send![class!(NSApplication), sharedApplication];
        let Some(app) = app else {
            return false;
        };
        let window: Option<Retained<AnyObject>> = msg_send![&*app, keyWindow];
        let Some(window) = window else {
            return false;
        };
        let responder: Option<Retained<AnyObject>> = msg_send![&*window, firstResponder];
        let Some(responder) = responder else {
            return false;
        };
        let is_text: Bool = msg_send![&*responder, isKindOfClass: class!(NSText)];
        if is_text.as_bool() {
            return true;
        }
        let answers: Bool = msg_send![&*responder, respondsToSelector: sel!(textInputType)];
        if !answers.as_bool() {
            return false;
        }
        let kind: i32 = msg_send![&*responder, textInputType];
        kind != 0
    }
}

#[cfg(not(target_os = "macos"))]
pub fn key_responder_edits_text() -> bool {
    false
}

#[cfg(target_os = "macos")]
fn send_to_responder(action: objc2::runtime::Sel) {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};

    unsafe {
        let app: Option<Retained<AnyObject>> = msg_send![class!(NSApplication), sharedApplication];
        if let Some(app) = app {
            let nothing: *const AnyObject = std::ptr::null();
            let _: Bool = msg_send![&*app, sendAction: action, to: nothing, from: nothing];
        }
    }
}

#[cfg(target_os = "macos")]
pub fn forward_undo() {
    send_to_responder(objc2::sel!(undo:));
}

#[cfg(target_os = "macos")]
pub fn forward_redo() {
    send_to_responder(objc2::sel!(redo:));
}

#[cfg(not(target_os = "macos"))]
pub fn forward_undo() {}

#[cfg(not(target_os = "macos"))]
pub fn forward_redo() {}

impl AppCoordinator {
    pub(crate) fn note_close_request(&self, action: &Action) {
        let mut history = self.key_history.lock();
        if !history.redo.is_empty() {
            history.forget_redo_after(&self.store().snapshot(), action);
        }
    }

    pub(crate) fn arrangement_before(&self, action: &Action) -> Option<Arrangement> {
        let state = self.store().snapshot();
        if !state.settings.undo_reopens_closed_tab {
            return None;
        }
        Arrangement::touched_by(&state, action)
    }

    pub(crate) fn remember_move(&self, before: Arrangement) {
        let state = self.store().snapshot();
        self.key_history
            .lock()
            .record(before, &state, Instant::now());
    }

    pub fn undo_or_reopen_closed_tab(&self) {
        let state = self.store().snapshot();
        let front = crate::menu_bridge::focused_window(&state);
        let move_back = self
            .key_history
            .lock()
            .next_move_back(&state)
            .filter(|step| in_window(step, front.as_ref()));
        let can_step = move_back.is_some() || self.command_enabled("reopenClosedTab", None);
        let idle = focused_field_is_idle(|field| field.can_undo);
        if !history_key_acts_on_tabs(&state, key_responder_edits_text(), idle, can_step) {
            forward_undo();
            return;
        }
        if let Some(move_back) = move_back {
            match self.dispatch_action(move_back) {
                Ok(_) => {
                    self.key_history.lock().moved_back();
                    ardia_telemetry::counts::count("undo_key_sidebar_moves");
                }
                Err(problem) => log::debug!("undo couldn't move the sidebar back: {problem}"),
            }
            return;
        }
        let window = crate::menu_bridge::focused_window(&state);
        let closed_tab = match state.newest_closed(window.as_ref()) {
            Some(ClosedEntry::Tab(entry)) => entry.tab_id.clone(),
            _ => None,
        };
        match self.dispatch_action(Action::ReopenClosed { window }) {
            Ok(outcome) => {
                if let Some(reopened) = outcome.reopened {
                    self.key_history
                        .lock()
                        .reopened(closed_tab.as_ref(), reopened);
                    ardia_telemetry::counts::count("undo_key_reopens");
                }
            }
            Err(problem) => log::debug!("undo found no closed tab to reopen: {problem}"),
        }
    }

    pub fn redo_or_close_reopened_tab(&self) {
        let state = self.store().snapshot();
        let front = crate::menu_bridge::focused_window(&state);
        let redo = self
            .key_history
            .lock()
            .next_redo(&state)
            .filter(|step| in_window(step, front.as_ref()));
        let idle = focused_field_is_idle(|field| field.can_redo);
        let acts =
            history_key_acts_on_tabs(&state, key_responder_edits_text(), idle, redo.is_some());
        let Some(redo) = redo.filter(|_| acts) else {
            forward_redo();
            return;
        };
        let moves = matches!(redo, Action::Rearrange { .. });
        match self.dispatch_action(redo) {
            Ok(_) if moves => {
                let after = self.store().snapshot();
                self.key_history.lock().moved_again(&after);
                ardia_telemetry::counts::count("redo_key_sidebar_moves");
            }
            Ok(_) => ardia_telemetry::counts::count("redo_key_recloses"),
            Err(problem) => log::debug!("redo couldn't run: {problem}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ardia_state::actions::NewTab;
    use ardia_state::ids::IdGen;
    use ardia_state::persistence::session::{LoadOptions, SessionData};
    use ardia_state::settings::SettingsPatch;

    fn act(state: &mut BrowserState, ids: &IdGen, action: Action) {
        state.apply(action, 2, ids).expect("action");
    }

    fn browser() -> (BrowserState, IdGen) {
        let ids = IdGen::with_launch("undo");
        let mut state = BrowserState::from_session(SessionData::fresh(LoadOptions::default()), 1);
        act(
            &mut state,
            &ids,
            Action::OpenWindow {
                kind: WindowKind::Main,
                profile: None,
                url: Some("https://a.example".into()),
                frame: None,
            },
        );
        (state, ids)
    }

    #[test]
    fn undo_reopens_a_tab_only_when_asked_and_nothing_edits_text() {
        let (mut state, ids) = browser();
        assert!(!history_key_acts_on_tabs(&state, false, false, true));
        act(
            &mut state,
            &ids,
            Action::UpdateSettings {
                patch: SettingsPatch::new().set("undoReopensClosedTab", true),
                from_sync: false,
            },
        );
        assert!(history_key_acts_on_tabs(&state, false, false, true));
        assert!(!history_key_acts_on_tabs(&state, true, false, true));
        assert!(!history_key_acts_on_tabs(&state, false, false, false));
        let window = state.window_order[0].clone();
        act(
            &mut state,
            &ids,
            Action::SetCommandBar {
                window,
                state: ardia_state::windows::CommandBarState {
                    open: true,
                    ..Default::default()
                },
            },
        );
        assert!(!history_key_acts_on_tabs(&state, false, false, true));
        assert!(!history_key_acts_on_tabs(&state, false, true, true));
        let window = state.window_order[0].clone();
        act(
            &mut state,
            &ids,
            Action::NewTab {
                window: window.clone(),
                tab: NewTab::default(),
            },
        );
        act(
            &mut state,
            &ids,
            Action::SetCommandBar {
                window,
                state: ardia_state::windows::CommandBarState {
                    open: true,
                    ..Default::default()
                },
            },
        );
        assert!(history_key_acts_on_tabs(&state, false, true, true));
        assert!(!history_key_acts_on_tabs(&state, false, false, true));
    }

    fn open(state: &mut BrowserState, ids: &IdGen, url: &str) -> ardia_state::TabId {
        let window = state.window_order[0].clone();
        let tab = NewTab {
            url: Some(url.into()),
            ..NewTab::default()
        };
        state
            .apply(Action::NewTab { window, tab }, 2, ids)
            .expect("tab")
            .tab
            .expect("id")
    }

    fn close(tab: &ardia_state::TabId) -> Action {
        Action::CloseTabs {
            tabs: vec![tab.clone()],
            last_closes_window: true,
        }
    }

    fn reopen(state: &mut BrowserState, ids: &IdGen) -> Reopened {
        let window = Some(state.window_order[0].clone());
        state
            .apply(Action::ReopenClosed { window }, 2, ids)
            .expect("reopen")
            .reopened
            .expect("what came back")
    }

    fn two_reopened() -> (BrowserState, IdGen, KeyHistory) {
        let (mut state, ids) = browser();
        for url in ["https://b.example", "https://c.example"] {
            let tab = open(&mut state, &ids, url);
            act(&mut state, &ids, close(&tab));
        }
        let mut history = KeyHistory::default();
        for _ in 0..2 {
            history.reopened(None, reopen(&mut state, &ids));
        }
        (state, ids, history)
    }

    #[test]
    fn redo_closes_what_undo_reopened_newest_first() {
        let (mut state, ids, mut history) = two_reopened();
        for left in [2, 1] {
            let redo = history.next_redo(&state).expect("redo");
            assert_eq!(history.redo.len(), left);
            history.forget_redo_after(&state, &redo);
            assert_eq!(history.redo.len(), left, "its own close keeps the history");
            assert_eq!(history.next_redo(&state), Some(redo.clone()));
            act(&mut state, &ids, redo);
        }
        assert!(history.next_redo(&state).is_none());
    }

    #[test]
    fn another_close_ends_the_redo_history() {
        let (mut state, ids, mut history) = two_reopened();
        let other = open(&mut state, &ids, "https://d.example");
        history.forget_redo_after(&state, &close(&other));
        assert!(history.redo.is_empty());
    }

    #[test]
    fn same_profile_drops_and_leaving_a_folder_are_remembered() {
        let (state, _) = browser();
        let window = state.window_order[0].clone();
        let tab = state.window(window.as_str()).expect("window").tab_ids[0].clone();
        let profile = state.tab(tab.as_str()).expect("tab").profile_id.clone();
        let drop = Action::DropTabsInProfile {
            tabs: vec![tab.clone()],
            profile,
            before: None,
            lane: ardia_state::actions::ProfileLane::Row,
        };
        assert!(Arrangement::touched_by(&state, &drop).is_some());
        let leave = Action::LeaveTileFolder { tabs: vec![tab] };
        assert!(Arrangement::touched_by(&state, &leave).is_some());
    }

    #[test]
    fn a_reopened_pin_can_be_closed_again_before_its_page_loads() {
        let (mut state, ids) = browser();
        let tab = open(&mut state, &ids, "https://b.example");
        act(
            &mut state,
            &ids,
            Action::SetPin {
                tab: tab.clone(),
                pin: Some(ardia_state::model::TabPin::Row),
            },
        );
        act(&mut state, &ids, close(&tab));
        let mut history = KeyHistory::default();
        history.reopened(None, reopen(&mut state, &ids));
        assert!(history.next_redo(&state).is_some());
    }

    #[test]
    fn what_is_already_closed_does_not_hide_older_redos() {
        let (mut state, ids, mut history) = two_reopened();
        let Some(Redoable::Close(Reopened::Tab(newest))) = history.redo.last() else {
            panic!("a reopened tab");
        };
        let newest = newest.clone();
        act(
            &mut state,
            &ids,
            Action::SetPin {
                tab: newest.clone(),
                pin: Some(ardia_state::model::TabPin::Row),
            },
        );
        act(&mut state, &ids, close(&newest));
        assert!(history.next_redo(&state).is_some());
        assert_eq!(history.redo.len(), 1);
    }

    #[test]
    fn sidebar_moves_go_back_and_forth_around_a_closed_tab() {
        let (mut state, ids) = browser();
        let window = state.window_order[0].clone();
        let first = state.window(window.as_str()).expect("window").tab_ids[0].clone();
        let second = state
            .apply(
                Action::NewTab {
                    window: window.clone(),
                    tab: NewTab {
                        url: Some("https://b.example".into()),
                        ..NewTab::default()
                    },
                },
                2,
                &ids,
            )
            .expect("tab")
            .tab
            .expect("id");
        let start = Instant::now();
        let mut history = KeyHistory::default();
        let mut shapes = Vec::new();
        for (step, action) in [
            Action::SetPin {
                tab: first,
                pin: Some(ardia_state::model::TabPin::Row),
            },
            Action::CreateGroup {
                tabs: vec![second.clone()],
                name: "Folder".into(),
            },
        ]
        .into_iter()
        .enumerate()
        {
            let before = Arrangement::touched_by(&state, &action).expect("tracked");
            shapes.push(before.clone());
            act(&mut state, &ids, action);
            history.record(before, &state, start + ONE_GESTURE * 2 * step as u32);
        }
        let end = shapes[0].current(&state).expect("window");
        act(
            &mut state,
            &ids,
            Action::CloseTabs {
                tabs: vec![second.clone()],
                last_closes_window: false,
            },
        );
        assert!(history.next_move_back(&state).is_none());
        let back = state
            .apply(
                Action::ReopenClosed {
                    window: Some(window),
                },
                2,
                &ids,
            )
            .expect("reopen")
            .reopened;
        let Some(Reopened::Tab(returned)) = back else {
            panic!("reopened {back:?}");
        };
        history.reopened(Some(&second), Reopened::Tab(returned.clone()));
        for expected in shapes.iter().rev() {
            let step = history.next_move_back(&state).expect("a move to undo");
            act(&mut state, &ids, step);
            history.moved_back();
            let mut expected = expected.clone();
            expected.rename_tab(&second, &returned);
            assert_eq!(expected.current(&state), Some(expected.clone()));
        }
        for _ in 0..2 {
            let step = history.next_redo(&state).expect("a move to redo");
            act(&mut state, &ids, step);
            history.moved_again(&state);
        }
        let mut end = end;
        end.rename_tab(&second, &returned);
        assert_eq!(end.current(&state), Some(end.clone()));
        assert!(matches!(
            history.next_redo(&state),
            Some(Action::CloseTabs { tabs, .. }) if tabs == [returned]
        ));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_undo_item_runs_through_ardia_when_it_reopens_tabs() {
        use ardia_engine::macos::menu::{MenuContext, MenuItem};
        fn find(items: &[MenuItem]) -> Option<&MenuItem> {
            items.iter().find_map(|item| match item {
                MenuItem::Command(c) if c.command == "undo" => Some(item),
                MenuItem::Standard(s) if s.action == "undo:" => Some(item),
                MenuItem::Submenu(menu) => find(&menu.items),
                _ => None,
            })
        }
        let mut bar = crate::menu_bridge::native::menu_bar(&MenuContext {
            app_name: "Ardia".into(),
            ..MenuContext::default()
        });
        let undo = |bar: &ardia_engine::macos::menu::MenuBar| {
            bar.menus.iter().find_map(|m| find(&m.items)).cloned()
        };
        assert!(matches!(undo(&bar), Some(MenuItem::Standard(_))));
        crate::menu_bridge::native::route_undo(&mut bar);
        match undo(&bar) {
            Some(MenuItem::Command(command)) => {
                assert_eq!(command.title, "Undo");
                assert!(command.shortcut.is_some());
            }
            other => panic!("undo stayed {other:?}"),
        }
        fn redo(items: &[MenuItem]) -> bool {
            items.iter().any(|item| match item {
                MenuItem::Command(c) => c.command == "redo" && c.shortcut.is_some(),
                MenuItem::Submenu(menu) => redo(&menu.items),
                _ => false,
            })
        }
        assert!(bar.menus.iter().any(|m| redo(&m.items)));
    }
}
