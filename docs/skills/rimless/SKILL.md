---
name: rimless
description: Inspect, troubleshoot, and configure a running Rimless software KVM daemon across macOS and Windows — query live topology/RTT, search & paste cross-machine clipboard history, transfer files, inspect live key/mouse translation telemetry, and safely edit cross-OS keymaps or crossing safety rules via JSON CLI.
---

# Rimless CLI & Automation Skill

Use this skill when the user asks you to inspect, diagnose, transfer context with, or configure Rimless on a Mac or Windows machine.

## 1. Locate the Rimless Binary

Rimless ships as a single multicall executable. Pick whichever exists on the current host:

- Standalone CLI (if on `PATH`): `rimless`
- macOS installed desktop app: `/Applications/Rimless.app/Contents/MacOS/rimless-desktop`
- Windows installed desktop app: `%LOCALAPPDATA%\Rimless\rimless-desktop.exe`

All CLI subcommands work identically on both `rimless` and `rimless-desktop` without launching a GUI window.

## 2. Inspect Live Status, Peers & Diagnostics

Always inspect live state before modifying settings:

```bash
# Full live daemon snapshot (host_id, peers, RTT, displays, permissions, active settings)
rimless status --json

# Sanitized troubleshooting report (safe to share; pairing code redacted, no raw keystrokes)
rimless diagnostics

# Recent daemon logs
rimless logs --limit 50 --json

# Detected physical displays (EDID mm dimensions, logical rect, DPI scale)
rimless displays --json
```

Check these fields first when diagnosing "crossing or input stopped working":
- `connected`, `peers[]`, `last_heartbeat_rtt_us`
- `accessibility_trusted`, `input_monitoring_trusted`, `capture_active` (macOS)
- `elevated` (Windows — needed to inject into Admin windows like Task Manager)
- `secure_input_active` (macOS password fields temporarily pause keyboard forwarding)
- `paused`, `cursor_locked`, `prevent_fullscreen_crossing` & `fullscreen_active`

## 3. Cross-Machine Clipboard History & File Transfer

Rimless maintains a local + synced cross-machine clipboard history (with automatic password-manager filtering):

```bash
# Search recent clipboard entries (supports @win, @mac, @local, @remote in query)
rimless clipboard history -q "@win error" --limit 20 --json

# Filter by kind (text | html | image | files) or source
rimless clipboard history --kind image --limit 10 --json
rimless clipboard history --source remote --pinned --json

# Read full text & metadata for one entry
rimless clipboard get <id> --json

# Restore entry to OS clipboard (add --copy-only to avoid synthesizing Cmd+V/Ctrl+V)
rimless clipboard paste <id> --copy-only
rimless clipboard paste <id> --plain

# Pin / delete / clear history
rimless clipboard pin <id>
rimless clipboard delete <id>
rimless clipboard clear          # preserves pinned items
```

Send a local file to a connected peer (encrypted TCP, SHA-256 verified, saved to `~/Downloads/Rimless` on the peer):

```bash
rimless send-file /path/to/artifact.zip --target <peer_host_id>
```

Pull an on-demand foreground window screenshot or metadata from a connected peer (requires the peer to explicitly allow context pulls via `rimless allow-grab <host_id>` or the Devices tab; automatically denied on lock screen, Secure Input, or ignored password managers):

```bash
# Grab the remote peer's active window PNG, save to ~/.config/rimless/context-grabs/, and copy to local clipboard
rimless grab --json
rimless grab --target <peer_host_id> --scope active-window --max-width 1920 --json

# Grab metadata only (app_id, window_title, bounds — no pixels, no Screen Recording permission needed)
rimless grab --scope metadata --json

# Authorize or revoke a trusted peer's permission to grab this host's active window
rimless allow-grab <peer_host_id>
rimless allow-grab <peer_host_id> --off
```

## 4. Live Input & Keymap Troubleshooting

Capture live physical-to-remote input translation events (pointer motion, scroll, key remapping, matched chord rule, foreground app):

```bash
# Enable daemon telemetry for 3 seconds, capture live events, and output JSON
rimless activity --capture-secs 3 --limit 80 --json

# Read already-buffered activity without waiting
rimless activity --limit 50 --json
```

## 5. Inspect & Update Cross-OS Keymaps (`KeyRuleConfig`)

Always read the current rules first so you merge rather than overwrite existing user chords:

```bash
# Read global keymap rules
rimless keymap get --json

# Read a specific peer's override (reports whether customized or inheriting global)
rimless keymap get --peer <peer_host_id> --json

# Apply updated KeyRuleConfig JSON via stdin (recommended) or --file
rimless keymap set --file - --json <<'JSON'
{
  "preset_mode": "by-name",
  "mac_to_windows_remaps": {},
  "windows_to_mac_remaps": {},
  "chord_rules": [
    {
      "id": "quit-cmd-q-to-alt-f4",
      "name": "Mac Cmd+Q -> Win Alt+F4",
      "enabled": true,
      "direction": "mac-to-windows",
      "trigger": {
        "mods": { "ctrl": false, "alt": false, "shift": false, "super_key": true },
        "key": "KeyQ"
      },
      "target": {
        "mods": { "ctrl": false, "alt": true, "shift": false, "super_key": false },
        "key": "F4"
      },
      "app_filter": []
    }
  ]
}
JSON

# Apply to one specific peer only, or reset a peer back to inheriting global rules
rimless keymap set --peer <peer_host_id> --file rules.json --json
rimless keymap reset --peer <peer_host_id> --json
```

Schema notes for `KeyRuleConfig`:
- `preset_mode`: `"by-name"` | `"by-position"` | `"custom"`
- `direction`: `"any"` | `"cross-os"` | `"mac-to-windows"` | `"windows-to-mac"` | `"same-os"`
- `trigger.mods` / `target.mods`: `{ ctrl, alt, shift, super_key }` (`super_key` = macOS Command / Windows Win)
- `key`: `KeyCode` variant name (e.g. `"KeyA"`..`"KeyZ"`, `"Digit0"`..`"Digit9"`, `"Tab"`, `"Space"`, `"CapsLock"`, `"Enter"`, `"Escape"`, `"F1"`..`"F12"`, `"ShiftLeft"`, `"ControlLeft"`)
- `app_filter`: list of case-insensitive foreground app substrings on the target OS (`[]` = all apps; e.g. `["idea", "code.exe"]`)

## 6. Inspect & Hot-Update Crossing & Safety Settings

```bash
# View current crossing, clipboard sync, lock sync, and clipboard history settings
rimless safety get --json

# Update individual flags directly
rimless safety set --edge-push-px 120 --prevent-fullscreen-crossing true --json
rimless safety set --crossing-modifier alt --dead-corner-mm 8 --json
rimless safety set --clipboard-mode bidirectional --clipboard-max-mb 16 --json

# Or apply a structured JSON patch
rimless safety set --json-patch '{"edge_push_px": 0, "shake_to_recall": true}' --json
```

## 7. Quick Control Commands

```bash
rimless switch [<target_host_id>]   # Cycle or jump active host focus
rimless lock --on | --off           # Lock/unlock cursor on local host
rimless pause / rimless resume      # Pause or resume sharing without disconnecting
rimless clipboard popup             # Toggle the floating clipboard history popup
rimless skill print                 # Print this skill document
```

## Safety Rules

- Never read or print `~/.config/rimless/identity.json` or `%APPDATA%\rimless\identity.json` (contains the Noise X25519 static private key).
- Use `rimless diagnostics` when exporting reports to share externally — it redacts pairing codes and omits secrets.
- Always run `rimless keymap get --json` before `rimless keymap set` so you preserve existing custom chords.
