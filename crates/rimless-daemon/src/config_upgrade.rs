//! Read the previous on-disk schema once. Only the current fields are serialized.
use serde_json::{json, Value};

pub(super) fn upgrade(root: &mut Value) {
    if let Some(safety) = root.get_mut("safety") {
        if safety["clipboard_mode"].is_null() {
            if let Some(enabled) = safety["clipboard_enabled"].as_bool() {
                safety["clipboard_mode"] = json!(if enabled { "bidirectional" } else { "off" });
            }
        }
    }
    if let Some(transport) = root.get_mut("transport") {
        if transport["awdl_enabled"].is_null() && transport["mode"] == "manual" {
            transport["awdl_enabled"] = json!(transport["priority"][0] == "awdl");
        }
    }
    if let Some(rules) = root.get_mut("key_rules") {
        upgrade_keys(rules);
    }
    if let Some(peers) = root.get_mut("trusted_peers").and_then(Value::as_object_mut) {
        for peer in peers.values_mut() {
            if let Some(rules) = peer.pointer_mut("/input_override/key_rules") {
                upgrade_keys(rules);
            }
        }
    }
}

fn upgrade_keys(rules: &mut Value) {
    let Some(map) = rules.as_object_mut() else {
        return;
    };
    let directions = ["mac_to_windows_remaps", "windows_to_mac_remaps"];
    if map.get("preset_mode").is_none_or(Value::is_null) {
        // Before presets, the directional maps were active, even if custom_* was empty.
        let position = json!({"AltLeft":"SuperLeft","AltRight":"SuperRight",
            "SuperLeft":"AltLeft","SuperRight":"AltRight"});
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
    fn migrate_legacy_settings_without_overwriting_current_ones() {
        let mut old = json!({
            "safety":{"clipboard_enabled":false},
            "transport":{"mode":"manual","priority":["awdl","lan"]},
            "key_rules":{"preset_mode":null,"mac_to_windows_remaps":{"AltLeft":"SuperLeft"},"custom_mac_to_windows_remaps":{}},
            "trusted_peers":{"peer":{"input_override":{"key_rules":{"preset_mode":"custom","mac_to_windows_remaps":{},"custom_mac_to_windows_remaps":{"SuperLeft":"AltLeft"}}}}}
        });
        upgrade(&mut old);
        assert_eq!(old["safety"]["clipboard_mode"], "off");
        assert_eq!(old["transport"]["awdl_enabled"], true);
        assert_eq!(old["key_rules"]["preset_mode"], "custom");
        assert_eq!(
            old["key_rules"]["mac_to_windows_remaps"]["AltLeft"],
            "SuperLeft"
        );
        assert_eq!(
            old.pointer(
                "/trusted_peers/peer/input_override/key_rules/mac_to_windows_remaps/SuperLeft"
            )
            .unwrap(),
            "AltLeft"
        );
        let mut current = json!({"safety":{"clipboard_enabled":true,"clipboard_mode":"off"},"transport":{"mode":"manual","priority":["awdl"],"awdl_enabled":false}});
        let before = current.clone();
        upgrade(&mut current);
        assert_eq!(current, before);
    }
}
