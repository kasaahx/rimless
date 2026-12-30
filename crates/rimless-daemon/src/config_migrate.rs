//! Versioned, chainable configuration schema migrations (`v0 -> v1 -> ...`).
//!
//! Each step is a pure `serde_json::Value` transform with unit tests against realistic
//! historical JSON payloads. Adding a new breaking schema change means incrementing
//! [`CURRENT_SCHEMA_VERSION`] and appending one `migrate_v{N}_to_v{N+1}` step.

use serde_json::{json, Value};

/// Current on-disk `config.json` schema version.
pub const CURRENT_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrateOutcome {
    /// Already at [`CURRENT_SCHEMA_VERSION`]; no rewrite needed.
    Unchanged,
    /// Upgraded in place from `from` to `to` (caller should back up the original file and save).
    Upgraded { from: u32, to: u32 },
    /// File was written by a newer Rimless release; caller must avoid overwriting it.
    NewerThanSupported { found: u32, supported: u32 },
}

/// Runs all required schema migrations in order until `root` reaches [`CURRENT_SCHEMA_VERSION`].
pub fn migrate(root: &mut Value) -> MigrateOutcome {
    let from = root
        .get("schema_version")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;

    if from > CURRENT_SCHEMA_VERSION {
        return MigrateOutcome::NewerThanSupported {
            found: from,
            supported: CURRENT_SCHEMA_VERSION,
        };
    }
    if from == CURRENT_SCHEMA_VERSION {
        return MigrateOutcome::Unchanged;
    }

    let mut version = from;
    if version < 1 {
        migrate_v0_to_v1(root);
        version = 1;
    }

    if let Some(obj) = root.as_object_mut() {
        obj.insert("schema_version".into(), json!(version));
    }
    MigrateOutcome::Upgraded { from, to: version }
}

/// Upgrades pre-versioned (`v0`, including `v0.2.0-beta.3`) configs to `v1`:
/// - Drops hardcoded internal heartbeat/watchdog tuning knobs so code defaults stay upgradeable
/// - Drops obsolete top-level `direction` and `safety.auto_send_files`
/// - Normalizes `gesture_mode` (`multitouch` -> `shortcut`, `multitouch-dock`/`native` -> `continuous`)
/// - Migrates legacy `clipboard_enabled`, `transport.mode/priority`, `double_tap_to_switch`,
///   old `0..24px` `edge_push_px`, and `custom_*_remaps`
fn migrate_v0_to_v1(root: &mut Value) {
    if let Some(obj) = root.as_object_mut() {
        obj.remove("direction");
        if let Some(mode) = obj.get("gesture_mode").and_then(Value::as_str) {
            obj.insert("gesture_mode".into(), json!(normalize_gesture_mode(mode)));
        }
    }

    if let Some(safety) = root.get_mut("safety").and_then(Value::as_object_mut) {
        if safety.get("clipboard_mode").is_none_or(|v| v.is_null()) {
            if let Some(enabled) = safety.get("clipboard_enabled").and_then(Value::as_bool) {
                safety.insert(
                    "clipboard_mode".into(),
                    json!(if enabled { "bidirectional" } else { "off" }),
                );
            }
        }
        safety.remove("clipboard_enabled");

        // Remove internal protocol timing parameters that must never freeze across upgrades.
        for key in [
            "active_heartbeat_ms",
            "idle_heartbeat_ms",
            "heartbeat_timeout_ip_ms",
            "heartbeat_timeout_awdl_ms",
            "auto_send_files",
        ] {
            safety.remove(key);
        }

        // Upgrade removed double-tap & old 0..24px slider values to the 0 / 120 / 300 px scale.
        if let Some(legacy_dt) = safety.remove("double_tap_to_switch") {
            let was_double_tap = legacy_dt.as_bool().unwrap_or(false);
            if let Some(px) = safety.get("edge_push_px").and_then(Value::as_f64) {
                if was_double_tap && px <= 0.0 {
                    safety.insert("edge_push_px".into(), json!(120.0));
                } else if px > 0.0 && px <= 24.0 {
                    let upgraded = if px <= 12.0 { 120.0 } else { 300.0 };
                    safety.insert("edge_push_px".into(), json!(upgraded));
                }
            }
        } else if safety.get("edge_push_px").and_then(Value::as_f64) == Some(6.0) {
            safety.insert("edge_push_px".into(), json!(120.0));
        }
    }

    if let Some(transport) = root.get_mut("transport").and_then(Value::as_object_mut) {
        if transport.get("awdl_enabled").is_none_or(|v| v.is_null())
            && transport.get("mode").and_then(Value::as_str) == Some("manual")
        {
            let first = transport
                .get("priority")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(Value::as_str);
            transport.insert("awdl_enabled".into(), json!(first == Some("awdl")));
        }
        transport.remove("mode");
        transport.remove("priority");
    }

    if let Some(rules) = root.get_mut("key_rules") {
        upgrade_keys(rules);
    }

    if let Some(peers) = root.get_mut("trusted_peers").and_then(Value::as_object_mut) {
        for peer in peers.values_mut() {
            if let Some(ov) = peer
                .get_mut("input_override")
                .and_then(Value::as_object_mut)
            {
                if let Some(mode) = ov.get("gesture_mode").and_then(Value::as_str) {
                    ov.insert("gesture_mode".into(), json!(normalize_gesture_mode(mode)));
                }
                if let Some(rules) = ov.get_mut("key_rules") {
                    upgrade_keys(rules);
                }
            }
        }
    }
}

fn normalize_gesture_mode(raw: &str) -> &str {
    match raw {
        "multitouch" | "shortcut" => "shortcut",
        "multitouch-dock" | "native" | "continuous" => "continuous",
        _ => "off",
    }
}

fn upgrade_keys(rules: &mut Value) {
    let Some(map) = rules.as_object_mut() else {
        return;
    };
    let directions = ["mac_to_windows_remaps", "windows_to_mac_remaps"];
    if map.get("preset_mode").is_none_or(Value::is_null) {
        let position = json!({
            "AltLeft": "SuperLeft",
            "AltRight": "SuperRight",
            "SuperLeft": "AltLeft",
            "SuperRight": "AltRight"
        });
        let preset = if directions
            .iter()
            .all(|key| map.get(*key) == Some(&position))
        {
            "by-position"
        } else if directions.iter().any(|key| {
            map.get(*key)
                .and_then(Value::as_object)
                .is_some_and(|m| !m.is_empty())
        }) {
            "custom"
        } else {
            "by-name"
        };
        map.insert("preset_mode".into(), json!(preset));
        if preset == "custom" {
            return;
        }
    }
    for key in directions {
        if let Some(custom) = map.remove(&format!("custom_{key}")) {
            map.insert(key.into(), custom);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_v0_payload_cleanly_to_v1() {
        let mut v0 = json!({
            "host_id": "MacAir-12345678",
            "direction": "bidirectional",
            "gesture_mode": "multitouch-dock",
            "safety": {
                "active_heartbeat_ms": 200,
                "heartbeat_timeout_ip_ms": 300,
                "clipboard_enabled": false,
                "auto_send_files": true,
                "double_tap_to_switch": false,
                "edge_push_px": 6.0
            },
            "transport": { "mode": "manual", "priority": ["awdl", "lan"] },
            "key_rules": {
                "preset_mode": null,
                "mac_to_windows_remaps": { "AltLeft": "SuperLeft" },
                "custom_mac_to_windows_remaps": {}
            },
            "trusted_peers": {
                "peer": {
                    "input_override": {
                        "gesture_mode": "multitouch",
                        "key_rules": {
                            "preset_mode": "custom",
                            "mac_to_windows_remaps": {},
                            "custom_mac_to_windows_remaps": { "SuperLeft": "AltLeft" }
                        }
                    }
                }
            }
        });

        assert_eq!(
            migrate(&mut v0),
            MigrateOutcome::Upgraded { from: 0, to: 1 }
        );
        assert_eq!(v0["schema_version"], 1);
        assert!(v0.get("direction").is_none());
        assert_eq!(v0["gesture_mode"], "continuous");
        assert_eq!(v0["safety"]["clipboard_mode"], "off");
        assert_eq!(v0["safety"]["edge_push_px"], 120.0);
        assert!(v0["safety"].get("heartbeat_timeout_ip_ms").is_none());
        assert!(v0["safety"].get("auto_send_files").is_none());
        assert!(v0["safety"].get("double_tap_to_switch").is_none());
        assert_eq!(v0["transport"]["awdl_enabled"], true);
        assert!(v0["transport"].get("mode").is_none());
        assert_eq!(v0["key_rules"]["preset_mode"], "custom");
        assert_eq!(
            v0.pointer("/trusted_peers/peer/input_override/gesture_mode")
                .unwrap(),
            "shortcut"
        );
        assert_eq!(
            v0.pointer(
                "/trusted_peers/peer/input_override/key_rules/mac_to_windows_remaps/SuperLeft"
            )
            .unwrap(),
            "AltLeft"
        );

        // Re-running on v1 is a pure no-op.
        let snapshot = v0.clone();
        assert_eq!(migrate(&mut v0), MigrateOutcome::Unchanged);
        assert_eq!(v0, snapshot);
    }

    #[test]
    fn flags_newer_schema_without_modifying_payload() {
        let mut future = json!({
            "schema_version": 99,
            "future_feature": { "enabled": true }
        });
        let before = future.clone();
        assert_eq!(
            migrate(&mut future),
            MigrateOutcome::NewerThanSupported {
                found: 99,
                supported: CURRENT_SCHEMA_VERSION
            }
        );
        assert_eq!(future, before);
    }
}
