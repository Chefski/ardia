use crate::actions::Action;
use crate::groups::TabGroup;
use crate::model::TabPin;
use crate::state::BrowserState;
use crate::{ProfileId, TabId, WindowId};

#[derive(Clone, Debug, PartialEq)]
pub struct PlacedTab {
    pub id: TabId,
    pub pin: Option<TabPin>,
    pub pinned_url: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Arrangement {
    pub window: WindowId,
    pub profile: ProfileId,
    pub tabs: Vec<PlacedTab>,
    pub groups: Vec<TabGroup>,
}

impl PartialEq for Arrangement {
    fn eq(&self, other: &Self) -> bool {
        let shape = |g: &TabGroup| {
            (
                g.id.clone(),
                g.parent_id.clone(),
                g.name.clone(),
                g.icon.clone(),
                g.color,
                g.pinned,
                g.tab_ids.clone(),
            )
        };
        self.window == other.window
            && self.profile == other.profile
            && self.tabs == other.tabs
            && self.groups.len() == other.groups.len()
            && self
                .groups
                .iter()
                .zip(&other.groups)
                .all(|(a, b)| shape(a) == shape(b))
    }
}

impl Arrangement {
    pub fn of(state: &BrowserState, window: &WindowId, profile: &ProfileId) -> Option<Arrangement> {
        let tabs = state
            .window(window.as_str())?
            .tab_ids
            .iter()
            .filter_map(|id| state.tab(id.as_str()))
            .filter(|tab| tab.profile_id == *profile)
            .map(|tab| PlacedTab {
                id: tab.id.clone(),
                pin: tab.pin.clone(),
                pinned_url: tab.pinned_url.clone(),
            })
            .collect();
        let mut groups: Vec<TabGroup> = state
            .groups
            .values()
            .filter(|g| g.window_id == *window && g.profile_id == *profile)
            .map(|g| (**g).clone())
            .collect();
        groups.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
        Some(Arrangement {
            window: window.clone(),
            profile: profile.clone(),
            tabs,
            groups,
        })
    }

    pub fn current(&self, state: &BrowserState) -> Option<Arrangement> {
        Arrangement::of(state, &self.window, &self.profile)
    }

    pub fn touched_by(state: &BrowserState, action: &Action) -> Option<Arrangement> {
        let tab = |id: &TabId| {
            state
                .tab(id.as_str())
                .map(|t| (t.window_id.clone(), t.profile_id.clone()))
        };
        let group = |id: &crate::GroupId| {
            state
                .groups
                .get(id)
                .map(|g| (g.window_id.clone(), g.profile_id.clone()))
        };
        let (window, profile) = match action {
            Action::MoveTab { tab: id, .. } | Action::SetPin { tab: id, .. } => tab(id),
            Action::MoveTabs { tabs, .. }
            | Action::PinTabs { tabs, .. }
            | Action::DropPinnedRows { tabs, .. }
            | Action::CreateGroup { tabs, .. }
            | Action::GroupTabs { tabs, .. }
            | Action::RemoveFromGroups { tabs }
            | Action::AddToTileFolder { tabs, .. } => tabs.first().and_then(tab),
            Action::LeaveTileFolder { tabs } => tabs.first().and_then(tab),
            Action::DropTabsInProfile {
                tabs,
                profile: target,
                ..
            } => tabs
                .first()
                .and_then(tab)
                .filter(|(_, profile)| profile == target),
            Action::AddToGroup { group: id, .. }
            | Action::DropIntoGroup { group: id, .. }
            | Action::Ungroup { group: id }
            | Action::MoveGroup { group: id, .. } => group(id),
            _ => None,
        }?;
        Arrangement::of(state, &window, &profile)
    }

    pub fn same_tabs(&self, other: &Arrangement) -> bool {
        self.tabs.len() == other.tabs.len()
            && self
                .tabs
                .iter()
                .all(|tab| other.tabs.iter().any(|t| t.id == tab.id))
    }

    pub fn rename_tab(&mut self, from: &TabId, to: &TabId) {
        let swap = |id: &mut TabId| {
            if id == from {
                *id = to.clone();
            }
        };
        self.tabs.iter_mut().for_each(|tab| swap(&mut tab.id));
        self.groups
            .iter_mut()
            .for_each(|g| g.tab_ids.iter_mut().for_each(swap));
    }
}
