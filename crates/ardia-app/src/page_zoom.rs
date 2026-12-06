use std::collections::{HashMap, HashSet};

use ardia_engine::{EngineProfileId, Services};
use ardia_state::ProfileId;

use crate::coordinator::AppCoordinator;
use crate::maps::ProfileMap;

pub const ZOOM_FACTOR_BASE: f64 = 1.2;

pub type ProfileKey = (EngineProfileId, u64);

pub fn zoom_level(factor: f64) -> f64 {
    factor.ln() / ZOOM_FACTOR_BASE.ln()
}

pub fn profiles_behind(
    profiles: &ProfileMap,
    applied: &HashMap<ProfileKey, u64>,
    factor: f64,
) -> Vec<(ProfileId, ProfileKey)> {
    let mut seen = HashSet::new();
    let mut behind: Vec<(ProfileId, ProfileKey)> = profiles
        .iter()
        .filter(|(profile, _)| !profile.is_incognito())
        .filter_map(|(profile, engine_profile)| {
            let key = (engine_profile, profiles.epoch(engine_profile)?);
            (applied.get(&key) != Some(&factor.to_bits())).then(|| (profile.clone(), key))
        })
        .collect();
    behind.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
    behind.retain(|(_, key)| seen.insert(*key));
    behind
}

impl AppCoordinator {
    pub(crate) fn apply_default_page_zoom(&self, factor: f64) {
        crate::webkit::page::set_default_zoom(factor);
        let Some(engine) = self.engine() else {
            return;
        };
        let behind = {
            let bridge = self.bridge.lock();
            profiles_behind(&bridge.profiles, &bridge.default_page_zoom, factor)
        };
        for (profile, key) in behind {
            let Some(dir) = self.service_profile_dir(&profile) else {
                continue;
            };
            self.bridge
                .lock()
                .default_page_zoom
                .insert(key, factor.to_bits());
            let reply = Services::new(engine.as_ref(), &dir)
                .sites()
                .set_default_zoom(zoom_level(factor));
            self.spawn(async move {
                if let Err(problem) = reply.await {
                    log::debug!("the engine didn't take the default page zoom: {problem}");
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine_profile(raw: u64) -> EngineProfileId {
        EngineProfileId::from_raw(raw).unwrap()
    }

    #[test]
    fn zoom_levels_are_chromium_powers_of_one_point_two() {
        assert_eq!(zoom_level(1.0), 0.0);
        assert!((zoom_level(1.2) - 1.0).abs() < 1e-12);
        assert!((ZOOM_FACTOR_BASE.powf(zoom_level(1.25)) - 1.25).abs() < 1e-12);
        assert!(zoom_level(0.5) < 0.0);
    }

    #[test]
    fn only_loaded_regular_profiles_still_on_another_default_are_behind() {
        let mut profiles = ProfileMap::default();
        let regular = ProfileId::new("p-1");
        let alias = ProfileId::new("p-alias");
        let private = ProfileId::incognito(&ardia_state::WindowId::new("w-1"), &regular);
        profiles.insert(regular, engine_profile(1));
        profiles.alias(alias, engine_profile(1));
        profiles.insert(private, engine_profile(2));
        let mut applied = HashMap::new();
        let behind = profiles_behind(&profiles, &applied, 1.25);
        assert_eq!(behind.len(), 1);
        let (_, key) = behind[0];
        assert_eq!(key.0, engine_profile(1));
        applied.insert(key, 1.25f64.to_bits());
        assert!(profiles_behind(&profiles, &applied, 1.25).is_empty());
        assert_eq!(profiles_behind(&profiles, &applied, 1.5).len(), 1);
    }
}
