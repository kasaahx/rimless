# Native pair validation on 2027-01-01

macOS 26.4.1 and Windows 10.0.26300 ran native debug daemons from
c163d32 with separate temporary homes, fresh identities and an SSH reverse
tunnel. The macOS self-test included the wait fix in 931e9c9. The default
workspace suite passed 193 tests. This was a supervised experiment with
temporary probes. The virtual cross-host runner does not perform these checks.

- The macOS hook self-test passed 20 consecutive runs. Wait for the completion
  flag because the hook clears swallowing before cursor restoration finishes.
- A synthetic F16 press and release crossed the native capture, TCP and
  injection path in each direction. A focused Win32 control and an AppKit
  responder observed both transitions. Physical HID, mouse forwarding,
  third-party applications and direct UDP delivery were outside this run.
- Each direction delivered text, a shared 98,505-byte PNG and a 131,073-byte
  file. Verify file contents as well as the clipboard path. Publish an explicit
  public.file-url from a short-lived macOS helper. An NSURL writer that exited
  immediately left no readable path in an earlier attempt.
- Ten additional round trips each performed three pause/resume pairs on the
  sender before writing unique text, with no intentional delay after the
  last acknowledgement. All 20 copies arrived within six seconds individually.
  Keep pumping the Windows owner's messages while polling. Failing to pump
  introduced a roughly five-second delay and an earlier timeout.

## Isolation limit

Use disposable OS accounts or VMs for future clipboard runs. A separate
Windows window station initially exposed zero formats, but the last fixture
also appeared on the interactive desktop. The propagation path is unresolved.
The previous history entry restored text and HTML, without the original
browser-specific formats. A separate config directory, pausing the normal
connection and an initially empty clipboard do not guarantee isolation.

### Concurrent clipboard activity

At 10:30:20.522 local time the Windows Kernel-Clipboard operational log
recorded event 705 for WeType. Event 706 at 10:30:20.757 identified WeType
as the clipboard owner and the regular Rimless desktop process as a reader.
macOS recorded WeType requesting plain text during the same test. Its
clipboard sync setting was enabled and both hosts were in its device list.
The log also recorded a write by Free Download Manager. These events
establish concurrent writers but do not identify the payload of each write.
Treat the run as delivery evidence only. For attribution, repeat on clean
accounts with third-party clipboard sync disabled and verify an offline
negative control before connecting the two test daemons.
