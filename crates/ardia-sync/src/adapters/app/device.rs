use std::collections::HashSet;
use std::sync::Arc;

use ardia_state::sync_engine::canon::utf16_len;
use ardia_state::sync_engine::canonical;
use ardia_state::sync_engine::scope::{
    Adapter, ApplyRecords, ExtractContext, Extraction, ScopeState, SnapshotFile, Transport,
    TransportError, pull_settled, snapshot_payload,
};
use ardia_state::sync_engine::{IndexMap, IndexSet};
use ardia_sync_protocol::NEEDS_PROFILES;
use serde_json::{Map, Value, json};

use crate::adapters::{CycleContext, DEVICE, RECEIVES_TABS, record_id};
use crate::links::has_profiles;

const PROFILE_REPLIES: &str = "profileReplies";

fn needs_profiles(record: &Value) -> bool {
    record.get(NEEDS_PROFILES) == Some(&Value::Bool(true))
}

pub(crate) fn answer_profile_request(
    app: &mut ScopeState,
    transport: &dyn Transport,
    device: &str,
    now: i64,
    compacted: bool,
) -> Result<u64, TransportError> {
    let requests: Map<_, _> = app
        .records
        .iter()
        .filter_map(|(key, record)| {
            let id = key.strip_prefix(DEVICE)?;
            (id != device && id == record.o.0 && needs_profiles(&record.v))
                .then(|| (id.to_owned(), Value::Bool(true)))
        })
        .collect();
    if requests.is_empty() {
        app.other.shift_remove(PROFILE_REPLIES);
        return Ok(0);
    }
    if let Some(done) = app
        .other
        .get_mut(PROFILE_REPLIES)
        .and_then(Value::as_object_mut)
    {
        done.retain(|id, _| requests.contains_key(id));
        if done.len() == requests.len() {
            return Ok(0);
        }
    }
    if app
        .records
        .get(&format!("{DEVICE}{device}"))
        .is_none_or(|r| r.v.is_null())
        || !pull_settled(app)
        || !has_profiles(app)
        || !app.outbox.is_empty()
        || app.journal.is_some()
        || !app.skipped_oversized.is_empty()
    {
        return Ok(0);
    }
    if compacted {
        app.other
            .insert(PROFILE_REPLIES.into(), Value::Object(requests));
        return Ok(0);
    }
    let payload = snapshot_payload(&SnapshotFile {
        v: 1,
        kind: "snapshot".into(),
        device: device.to_owned(),
        at: now,
        vv: Default::default(),
        seen: app.seen.clone(),
        records: app.records.clone(),
    });
    if transport
        .max_payload_bytes()
        .is_some_and(|limit| payload.len() > limit)
    {
        return Ok(0);
    }
    transport.write(crate::APP_SCOPE, &payload)?;
    app.other
        .insert(PROFILE_REPLIES.into(), Value::Object(requests));
    Ok(utf16_len(&payload))
}

pub struct DeviceAdapter {
    key: String,
    retired: bool,
    joining: bool,
    record: Value,
    removed: Arc<HashSet<String>>,
}

impl DeviceAdapter {
    pub fn new(cx: &CycleContext, retired: bool) -> Self {
        let (order, joining) = {
            let state = cx.view.state();
            let doc = cx.doc.lock();
            let order: Vec<Value> = state
                .profile_order
                .iter()
                .filter_map(|id| {
                    doc.profiles
                        .get(id.as_str())
                        .filter(|l| l.enabled)
                        .map(|l| Value::String(l.sync_id.clone()))
                })
                .collect();
            (order, !retired && doc.joining)
        };
        let mut record = Map::new();
        record.insert("n".into(), Value::String(cx.device_name.clone()));
        record.insert("k".into(), Value::String("mac".into()));
        record.insert("f".into(), json!([RECEIVES_TABS]));
        if let Some(v) = &cx.details.version {
            record.insert("v".into(), Value::String(v.clone()));
        }
        if let Some(os) = &cx.details.os {
            record.insert("os".into(), Value::String(os.clone()));
        }
        if !order.is_empty() {
            record.insert("o".into(), Value::Array(order));
        }
        DeviceAdapter {
            key: format!("{DEVICE}{}", cx.device_id),
            retired,
            joining,
            record: Value::Object(record),
            removed: if retired {
                Arc::new(HashSet::new())
            } else {
                cx.removed_device_keys.clone()
            },
        }
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

impl Adapter for DeviceAdapter {
    fn prefix(&self) -> &str {
        DEVICE
    }

    fn extracts_only_from(&self) -> Option<u64> {
        if self.retired || self.joining || !self.removed.is_empty() {
            return None;
        }
        Some(fnv1a_64(canonical(&self.record).as_bytes()))
    }

    fn publish_after_pull(&self) -> bool {
        self.joining
    }

    fn extract(&mut self, cx: &ExtractContext) -> Option<Extraction> {
        let mut values = IndexMap::new();
        if !self.retired {
            let mut record = self.record.clone();
            if self.joining {
                let app = cx.state();
                let device = record_id(DEVICE, &self.key);
                let saw_peer = app.seen.keys().any(|id| id != device);
                if app.await_remote == Some(true) && !saw_peer {
                    return None;
                }
                if saw_peer && !has_profiles(app) {
                    record[NEEDS_PROFILES] = Value::Bool(true);
                }
            }
            values.insert(self.key.clone(), record);
        }
        let mine = self.key.clone();
        let gone = self.removed.clone();
        Some(Extraction::of(values).ignoring(move |key| key != mine && !gone.contains(key)))
    }

    fn apply(
        &mut self,
        _: &IndexMap<String, Value>,
        _: &IndexSet<String>,
        _: &ApplyRecords,
    ) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::APP_SCOPE;
    use crate::adapters::tests_support::{MemoryTransport, run_cycle_with_clock};
    use ardia_state::sync_engine::scope::SyncRecord;

    #[test]
    fn a_join_needs_a_peer_before_it_can_request_missing_profiles() {
        let mut adapter = DeviceAdapter {
            key: "dev:pc".into(),
            retired: false,
            joining: true,
            record: json!({"n": "Windows", "k": "mac"}),
            removed: Arc::default(),
        };
        for seen in [vec![], vec!["pc"], vec!["mac"], vec!["pc", "mac"]] {
            for waiting in [true, false] {
                for (value, valid) in [
                    (Value::Null, false),
                    (json!({"n": "incomplete"}), false),
                    (json!({"n": "Personal", "c": "blue", "d": true}), true),
                ] {
                    let mut state = ScopeState {
                        await_remote: waiting.then_some(true),
                        seen: seen.iter().map(|id| (id.to_string(), 1)).collect(),
                        ..ScopeState::default()
                    };
                    state.records.insert(
                        "prof:p".into(),
                        SyncRecord {
                            h: ardia_state::sync_engine::format_hlc(1, 0, "mac"),
                            v: value,
                            o: ("mac".into(), 1),
                        },
                    );
                    let result = adapter.extract(&ExtractContext::new(&state, 2));
                    let peer = seen.contains(&"mac");
                    assert_eq!(result.is_some(), peer || !waiting);
                    if let Some(result) = result {
                        assert_eq!(needs_profiles(&result.values["dev:pc"]), peer && !valid);
                    }
                }
            }
        }
    }

    #[test]
    fn a_profile_reply_cannot_retire_the_original_logs() {
        let transport = MemoryTransport::default();
        let now = 1_795_000_000_000;
        transport.inject_at(
            APP_SCOPE,
            "mac",
            now - 36_000_000,
            vec![
                ("dev:mac", json!({"n": "Mac", "k": "mac"})),
                ("prof:p", json!({"n": "Personal", "c": "blue", "d": true})),
            ],
        );
        transport.inject_at(
            APP_SCOPE,
            "pc",
            now,
            vec![(
                "dev:pc",
                json!({"n": "Windows", "k": "mac", "needsProfiles": true}),
            )],
        );
        let mut state = ScopeState::default();
        run_cycle_with_clock(&transport, APP_SCOPE, &mut state, "mac", vec![], &|| now);
        assert_eq!(state.files.len(), 2);
        let originals = transport.read(APP_SCOPE, &[]).unwrap().files;
        let mut cancelled = state.clone();
        cancelled.records["dev:pc"].v = Value::Null;
        assert_eq!(
            answer_profile_request(&mut cancelled, &transport, "mac", now, false).unwrap(),
            0
        );
        assert!(!cancelled.other.contains_key(PROFILE_REPLIES));
        let mut compacted = state.clone();
        assert_eq!(
            answer_profile_request(&mut compacted, &transport, "mac", now, true).unwrap(),
            0
        );
        assert_eq!(
            answer_profile_request(&mut compacted, &transport, "mac", now, false).unwrap(),
            0
        );
        state.pending = 1;
        assert_eq!(
            answer_profile_request(&mut state, &transport, "mac", now, false).unwrap(),
            0
        );
        let mut state = ScopeState::from_value(&state.to_value()).unwrap();
        state.pending = 0;
        assert!(answer_profile_request(&mut state, &transport, "mac", now, false).unwrap() > 0);
        let mut state = ScopeState::from_value(&state.to_value()).unwrap();
        assert_eq!(
            answer_profile_request(&mut state, &transport, "mac", now, false).unwrap(),
            0
        );
        run_cycle_with_clock(&transport, APP_SCOPE, &mut state, "mac", vec![], &|| {
            now + 15_000
        });
        let after = transport.read(APP_SCOPE, &[]).unwrap().files;
        for original in originals {
            assert!(
                after.contains(&original),
                "a reply must leave both logs in place"
            );
        }
        assert_eq!(after.len(), 3);
    }
}
