# Changelog

## 0.2.0-beta.3 — protocol 4

- The desktop waits for two failed polls before showing the service as offline and avoids overlapping activity requests.
- Windows retries busy IPC pipes briefly, bounds startup waits and reserves more stack space for CLI startup.
- Enable automatic update checks in System to see new GitHub releases while settings are open. Downloads remain manual.

## 0.2.0-beta.2 — protocol 4

- The macOS application menu now shows Rimless when launched directly from the release executable.
- Upgrade both computers together. Protocol 4 requires a compatible peer.
- Reconnects skip connected peers and back off after failed attempts. Background retries no longer show manual connection alerts.
- Update links now open the kasaahx/rimless releases page. On macOS, disable login startup in the previous app before upgrading, then re-enable it and recheck Accessibility and Input Monitoring permissions in the new app.

## 0.2.0-beta.1 — protocol 3

### Upgrading from 0.1.1

1. Pause sharing and fully quit Rimless on **each** computer. Closing the settings window leaves the service running. Stop any standalone CLI daemon too.
2. Install the same beta on both computers, then check **System & Help → Version and updates**. Protocol 3 cannot connect to protocol 1. A direct connection to an old listener may close before the listener reports its version.
3. Keep the existing configuration. Device identity, trusted peers, layout, hotkeys and file sending preferences carry over. Existing peers need local confirmation for incoming files unless you explicitly allow automatic receipt. A changed device key requires verification again.
4. Recheck system permissions, enable sharing, and test both crossing directions. If upgrading a legacy service-only installation, disable and re-enable login startup once. To roll back, quit both copies and restore the older build on both computers together.

### Changes

- File transfers now wait for recipient approval and report completion after the receiver verifies and saves the file.
- Key and button transitions use ordered delivery. Edge switching supports a quick return across the same seam, and the layout remembers offline displays.
- Nearby incompatible devices show the remote protocol version and which computer needs updating. Manual update checks open the project’s GitHub Releases page in the default browser.
- Diagnostics omit device identifiers, addresses, paths, pairing and security codes, clipboard data, file names and raw logs. Older diagnostic reports can include a pairing code. See [Security](SECURITY.md) before filing a bug.
- Headless tests can exchange control frames with capture, injection, cursor changes and lock synchronization disabled.
