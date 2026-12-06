use super::*;
use crate::arrangement::Arrangement;

impl Tx<'_> {
    pub(super) fn rearrange(
        &mut self,
        from: &Arrangement,
        to: &Arrangement,
    ) -> Result<(), ActionError> {
        if from.current(self.s).as_ref() != Some(from) || !from.same_tabs(to) {
            return Err(ActionError::Invalid("the sidebar changed since then"));
        }
        let mut groups = (*self.s.groups).clone();
        groups.retain(|_, g| g.window_id != from.window || g.profile_id != from.profile);
        for saved in &to.groups {
            let mut group = saved.clone();
            if let Some(now) = self.s.groups.get(&saved.id) {
                group.collapsed = now.collapsed;
                group.shown_tab_ids = now.shown_tab_ids.clone();
            }
            groups.insert(group.id.clone(), Arc::new(group));
        }
        self.set_groups(groups);
        for placed in &to.tabs {
            let moved = self
                .s
                .tabs
                .get(&placed.id)
                .is_some_and(|t| t.pin != placed.pin || t.pinned_url != placed.pinned_url);
            if moved && let Some(tab) = self.tab_mut(&placed.id) {
                tab.pin = placed.pin.clone();
                tab.pinned_url = placed.pinned_url.clone();
            }
        }
        if let Some(w) = self.window_mut(&from.window) {
            let mut wanted = to.tabs.iter().map(|t| t.id.clone());
            for id in &mut w.tab_ids {
                if to.tabs.iter().any(|t| t.id == *id)
                    && let Some(next) = wanted.next()
                {
                    *id = next;
                }
            }
        }
        self.reorder_window(&from.window);
        Ok(())
    }
}
