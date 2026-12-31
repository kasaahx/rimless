#!/usr/bin/env python3
"""Automated real-macOS driver & gesture verification harness for Rimless.

Runs against the real macOS WindowServer, IOKit/SkyLight IOHIDEvent pipeline,
AppKit NSEvent responder stack, and Rimless's live CGEventTap capture hook.

Modes:
  Default (safe even while screen is locked; does not disturb desktop):
    1. WindowServer CGEventTap loopback matrix for EVERY InputInjector gesture & input
       (verifies CGEvent private fields, attached IOHIDEvent + Velocity, and AppKit NSEvent(cgEvent:))
    2. Separate-process AppKit NSApplication delivery via CGEventPostToPid
    3. Live hook.rs (start_capture_with_safety) swallow, DockSwipe capture,
       RIMLESS_MAGIC_TAG loopback bypass, and triple-Escape emergency recovery

  --live-desktop (requires unlocked screen):
    4. Real floating NSWindow/NSView Cocoa responder chain delivery via global CGEventPost
       (saves and restores cursor position)

  --system-gestures (requires unlocked screen):
    5. Live Dock & NotificationCenter CGWindowList state-transition verification
       for Mission Control, Show Desktop, and Notification Center (cleanly dismissed afterward)
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time

REPO_ROOT = Path(__file__).resolve().parents[3]
PROBE_SWIFT = Path(__file__).resolve().parent / "macos_appkit_probe.swift"


def compile_swift_probe() -> Path:
    digest = hashlib.sha256(PROBE_SWIFT.read_bytes()).hexdigest()[:12]
    out = Path(tempfile.gettempdir()) / f"rimless-macos-appkit-probe-{digest}"
    if not out.exists():
        print(f"[build] compiling {PROBE_SWIFT.name} -> {out}", flush=True)
        subprocess.run(
            ["swiftc", "-O", str(PROBE_SWIFT), "-o", str(out)],
            check=True,
        )
    return out


def build_selftest_binary() -> Path:
    print("[build] cargo build -p rimless-driver --example macos_selftest", flush=True)
    subprocess.run(
        ["cargo", "build", "-p", "rimless-driver", "--example", "macos_selftest"],
        cwd=REPO_ROOT,
        check=True,
    )
    binary = REPO_ROOT / "target" / "debug" / "examples" / "macos_selftest"
    if not binary.exists():
        raise RuntimeError(f"missing built example binary: {binary}")
    return binary


def read_json_lines(proc, ready_event: threading.Event, records: list):
    assert proc.stdout is not None
    for raw in proc.stdout:
        line = raw.strip()
        if not line:
            continue
        try:
            obj = json.loads(line)
        except json.JSONDecodeError:
            continue
        records.append(obj)
        if obj.get("kind") == "ready":
            ready_event.set()


def start_probe(probe_bin: Path, *args: str):
    proc = subprocess.Popen(
        [str(probe_bin), *args],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        bufsize=1,
    )
    records: list[dict] = []
    ready = threading.Event()
    t = threading.Thread(target=read_json_lines, args=(proc, ready, records), daemon=True)
    t.start()
    if not ready.wait(timeout=5.0):
        proc.kill()
        stderr = proc.stderr.read() if proc.stderr else ""
        raise RuntimeError(f"probe {args} did not become ready. stderr={stderr}")
    return proc, t, records


def finish_probe(proc, thread: threading.Thread, timeout: float = 8.0):
    proc.wait(timeout=timeout)
    thread.join(timeout=2.0)
    if proc.returncode != 0:
        stderr = proc.stderr.read() if proc.stderr else ""
        raise RuntimeError(f"probe exited {proc.returncode}: {stderr}")


def inspect_env(probe_bin: Path) -> dict:
    raw = subprocess.check_output([str(probe_bin), "inspect-env"], text=True, timeout=10)
    return json.loads(raw.strip().splitlines()[-1])


def window_snapshot(probe_bin: Path) -> dict:
    raw = subprocess.check_output([str(probe_bin), "window-snapshot"], text=True, timeout=10)
    return json.loads(raw.strip().splitlines()[-1])


def suite_tap_matrix(probe_bin: Path, selftest_bin: Path):
    print("\n=== Suite 1: WindowServer CGEventTap + IOHIDEvent + NSEvent(cgEvent:) Matrix ===", flush=True)
    proc, reader, records = start_probe(
        probe_bin, "tap-monitor", "--duration", "6.0", "--swallow-magic"
    )
    try:
        started = time.monotonic()
        subprocess.run([str(selftest_bin), "inject-matrix"], check=True, timeout=10)
        injection_seconds = time.monotonic() - started
    finally:
        finish_probe(proc, reader)

    events = [r for r in records if r.get("kind") == "tap_event"]
    assert events, "tap-monitor captured zero RIMLESS_MAGIC_TAG events"

    def find(pred):
        return [e for e in events if pred(e)]

    # 1. DockSwipe Horizontal (motion=1, flavor=3) via ThreeFingerSwipeEngine
    horiz = find(lambda e: e["cg_type"] == 30 and (e.get("hid") or {}).get("motion") == 1 and (e.get("hid") or {}).get("flavor") == 3)
    assert any(e["hid"]["phase"] == 1 and e["hid"]["progress"] > 0.01 and e.get("f110") == 23 and e.get("f123") == 1.0 for e in horiz), f"horizontal Began invalid: {horiz}"
    assert any(e["hid"]["phase"] == 2 and e["hid"]["progress"] > 0.01 for e in horiz), f"horizontal Changed missing: {horiz}"
    assert any(e["hid"]["phase"] == 4 and abs(e["hid"].get("vel_x", 0.0)) >= 2.0 for e in horiz), f"horizontal Ended velocity missing: {horiz}"
    print(f"  PASS: Horizontal DockSwipe ({len(horiz)} frames, CGEvent + IOHIDEvent + Velocity)")

    # 2. DockSwipe Vertical Up & Down (Mission Control / App Expose, motion=2, flavor=3)
    vert = find(lambda e: e["cg_type"] == 30 and (e.get("hid") or {}).get("motion") == 2 and (e.get("hid") or {}).get("flavor") == 3)
    assert any(e["hid"]["phase"] == 1 and e["hid"]["progress"] > 0.05 and e.get("f123") == 2.0 and e.get("f165") == 2.0 for e in vert), f"vertical Up Began invalid: {vert}"
    assert any(e["hid"]["phase"] == 1 and e["hid"]["progress"] < -0.05 for e in vert), f"vertical Down Began invalid: {vert}"
    assert any(e["hid"]["phase"] == 4 and e["hid"].get("vel_y", 0.0) > 2.0 for e in vert), f"vertical Up Ended vel missing: {vert}"
    assert any(e["hid"]["phase"] == 4 and e["hid"].get("vel_y", 0.0) < -2.0 for e in vert), f"vertical Down Ended vel missing: {vert}"
    print(f"  PASS: Vertical DockSwipe Up/Down ({len(vert)} frames, signed Began + Velocity)")

    # 3. DockSwipe Pinch Spread & Pinch In (Show Desktop / Launchpad, motion=3, flavor=3)
    pinch = find(lambda e: e["cg_type"] == 30 and (e.get("hid") or {}).get("motion") == 3 and (e.get("hid") or {}).get("flavor") == 3)
    assert any(e["hid"]["phase"] == 1 and e["hid"]["progress"] > 0.05 and e.get("f123") == 3.0 and e.get("f165") == 3.0 for e in pinch), f"pinch Spread Began invalid: {pinch}"
    assert any(e["hid"]["phase"] == 1 and e["hid"]["progress"] < -0.05 for e in pinch), f"pinch Launchpad Began invalid: {pinch}"
    assert any(e["hid"]["phase"] == 4 and e["hid"].get("vel_x", 0.0) > 2.0 for e in pinch), f"pinch Spread Ended vel missing: {pinch}"
    assert any(e["hid"]["phase"] == 4 and e["hid"].get("vel_x", 0.0) < -2.0 for e in pinch), f"pinch Launchpad Ended vel missing: {pinch}"
    print(f"  PASS: 4/5-Finger Pinch DockSwipe Spread/Pinch ({len(pinch)} frames, signed Began + Velocity)")

    # Companion e29 gesture markers emitted alongside DockSwipes
    companions = find(lambda e: e["cg_type"] == 29 and e.get("f110") == 0)
    assert len(companions) >= 10, f"expected companion e29 markers, got {len(companions)}"

    # 4. Notification Center must NEVER emit DockSwipe type-30 horizontal events (prevents switching Spaces!)
    nc_dock_swipes = find(lambda e: e["cg_type"] == 30 and (e.get("hid") or {}).get("flavor") == 1)
    assert len(nc_dock_swipes) == 0, f"Notification Center wrongly emitted DockSwipe type-30 events: {nc_dock_swipes}"
    assert len(horiz) == 3, f"Expected exactly 3 horizontal DockSwipe frames (no extra Space switch from NC), got {len(horiz)}"
    res_nc = subprocess.run(
        [str(selftest_bin), "test-notification-center-ax"],
        text=True,
        capture_output=True,
        timeout=10,
    )
    if res_nc.returncode != 0:
        raise RuntimeError(f"test-notification-center-ax failed: {res_nc.stderr.strip()}")
    print(f"  {res_nc.stdout.strip()} (0 horizontal DockSwipe leaks)")

    # 5. BeginGesture (ns_type=19) & EndGesture (ns_type=20)
    begins = find(lambda e: e.get("ns_type") == 19)
    ends = find(lambda e: e.get("ns_type") == 20)
    assert len(begins) >= 2 and len(ends) >= 2, f"expected BeginGesture/EndGesture brackets, got begins={len(begins)} ends={len(ends)}"

    # 6. MagnifyPhased (cg_type=29, f110=8 -> NSEventType.magnify == 30)
    mags = find(lambda e: e["cg_type"] == 29 and e.get("ns_type") == 30)
    assert [e.get("ns_phase") for e in mags] == [1, 4, 8], f"magnify phases mismatch: {mags}"
    assert abs(mags[1].get("ns_magnification", 0.0) - 0.25) < 0.01, f"magnify delta mismatch: {mags}"
    print("  PASS: MagnifyPhased (BeginGesture + Began/Changed(+0.25)/Ended + EndGesture)")

    # 7. Rotate (ns_type=18)
    rots = find(lambda e: e.get("ns_type") == 18)
    assert [e.get("ns_phase") for e in rots] == [1, 4, 8], f"rotate phases mismatch: {rots}"
    assert abs(rots[1].get("ns_rotation", 0.0) - 18.0) < 0.01, f"rotate degrees mismatch: {rots}"
    print("  PASS: Rotate (BeginGesture + Began/Changed(+18deg)/Ended + EndGesture)")

    # 8. SmartMagnify (ns_type=32)
    smart = find(lambda e: e.get("ns_type") == 32)
    assert len(smart) >= 1, f"SmartMagnify missing from tap events"
    print("  PASS: SmartMagnify (NSEvent.EventType.smartMagnify)")

    # 9. ScrollPhased + TwoFingerSwipeTracker -> NavigationSwipe Back (ns_type=31)
    scrolls = find(lambda e: e["cg_type"] == 22)
    assert len(scrolls) >= 3 and all(e.get("is_continuous") == 1 for e in scrolls), f"continuous scroll missing: {scrolls}"
    swipes = find(lambda e: e.get("ns_type") == 31)
    assert len(swipes) == 2, f"expected Began + Ended NavigationSwipe, got {swipes}"
    assert swipes[0].get("ns_phase") == 1 and swipes[0].get("ns_dx") == 1.0, f"bad NavSwipe Began: {swipes[0]}"
    assert swipes[1].get("ns_phase") == 8 and swipes[1].get("ns_dx") == 0.0, f"bad NavSwipe Ended: {swipes[1]}"
    print("  PASS: Phased Trackpad Scroll + NavigationSwipe Back (Began(dx=1.0) + Ended(0))")

    # 10. LookUp (Ctrl+Cmd+D -> key_code=2, Control=0x40000 | Command=0x100000)
    lookup = [
        (e["cg_type"], e.get("flags", 0) & 0x140000)
        for e in events if e.get("key_code") == 2 and e["cg_type"] in (10, 11)
    ]
    assert lookup == [(10, 0x140000), (11, 0x140000)], (
        f"LookUp Ctrl+Cmd+D expected down/up with both modifiers, got {lookup}, "
        f"matrix took {injection_seconds:.2f}s, captured {len(events)} events"
    )
    print("  PASS: LookUp (Ctrl+Cmd+D keyDown/keyUp)")

    # 11. Discrete DockSwipe Left -> Ctrl+ArrowRight (key_code=124, Control|NumPad|Fn = 0xA40000)
    space_downs = find(
        lambda e: e["cg_type"] == 10
        and e.get("key_code") == 124
        and (e.get("flags", 0) & 0xA40000) == 0xA40000
    )
    assert len(space_downs) >= 1, f"Discrete DockSwipe Ctrl+ArrowRight missing"
    print("  PASS: Discrete DockSwipe Left (Ctrl+ArrowRight with NumericPad|SecondaryFn)")

    # 12. Mouse double-click (clickState=1 then clickState=2)
    clicks = find(lambda e: e["cg_type"] == 1)
    click_states = [e.get("click_state") for e in clicks]
    assert 1 in click_states and 2 in click_states, f"double-click clickState missing: {click_states}"
    print(f"  PASS: Mouse Double-Click synthesis (clickStates={click_states})")


def suite_appkit_pid(probe_bin: Path, selftest_bin: Path):
    print("\n=== Suite 2: Cross-Process AppKit NSApplication Delivery (Screen-Lock Safe) ===", flush=True)
    app_proc, app_reader, app_records = start_probe(
        probe_bin, "appkit-window", "--mode", "pid", "--timeout", "3.0"
    )
    ready_rec = next(r for r in app_records if r.get("kind") == "ready")
    target_pid = str(ready_rec["pid"])
    qx = str(ready_rec["qx"])
    qy = str(ready_rec["qy"])

    tap_proc, tap_reader, _ = start_probe(
        probe_bin,
        "tap-monitor",
        "--duration",
        "2.2",
        "--swallow-magic",
        "--forward-pid",
        target_pid,
    )
    try:
        subprocess.run(
            [str(selftest_bin), "inject-appkit", "--x", qx, "--y", qy],
            check=True,
            timeout=10,
        )
    finally:
        finish_probe(tap_proc, tap_reader)
        finish_probe(app_proc, app_reader)

    delivered = [r for r in app_records if r.get("kind") == "app_event"]
    assert any(e.get("ns_type") == 30 and abs(e.get("mag", 0.0) - 0.25) < 0.01 for e in delivered), f"AppKit missed Magnify: {delivered}"
    assert any(e.get("ns_type") == 18 and abs(e.get("rot", 0.0) - 18.0) < 0.01 for e in delivered), f"AppKit missed Rotate: {delivered}"
    assert any(e.get("ns_type") == 32 for e in delivered), f"AppKit missed SmartMagnify: {delivered}"
    assert any(e.get("ns_type") == 31 and e.get("dx") == 1.0 for e in delivered), f"AppKit missed NavSwipe: {delivered}"
    assert any(e.get("ns_type") == 10 and e.get("key_code") == 2 for e in delivered), f"AppKit missed LookUp Ctrl+Cmd+D: {delivered}"
    assert any(e.get("ns_type") == 1 and e.get("click_count", 0) >= 2 for e in delivered), f"AppKit missed Double-Click: {delivered}"
    print(f"  PASS: Live NSApplication.sendEvent received all 6 gesture/input classes ({len(delivered)} NSEvents)")


def suite_hook_swallow(selftest_bin: Path):
    print("\n=== Suite 3: Live hook.rs CGEventTap Swallow, Bypass & Emergency Escape ===", flush=True)
    res = subprocess.run(
        [str(selftest_bin), "test-hook-swallow"],
        text=True,
        capture_output=True,
        timeout=15,
    )
    if res.stdout.strip():
        print("  " + res.stdout.strip())
    if res.returncode != 0:
        raise RuntimeError(f"test-hook-swallow failed: {res.stderr.strip()}")


def suite_live_desktop_nsview(probe_bin: Path, selftest_bin: Path):
    print("\n=== Suite 4: Unlocked Desktop Live NSWindow/NSView Responder Chain ===", flush=True)
    app_proc, app_reader, app_records = start_probe(
        probe_bin, "appkit-window", "--mode", "live", "--timeout", "3.5"
    )
    ready_rec = next(r for r in app_records if r.get("kind") == "ready")
    qx = str(ready_rec["qx"])
    qy = str(ready_rec["qy"])
    try:
        subprocess.run(
            [str(selftest_bin), "inject-appkit", "--x", qx, "--y", qy, "--warp"],
            check=True,
            timeout=10,
        )
    finally:
        finish_probe(app_proc, app_reader)

    view_events = [r for r in app_records if r.get("kind") == "view_event"]
    methods = {e.get("method") for e in view_events}
    for required in ("magnify", "rotate", "smartMagnify", "swipe", "scrollWheel", "keyDown", "mouseDown"):
        assert required in methods, f"NSView responder missed `{required}`. Received: {view_events}"
    print(f"  PASS: Real NSView responders invoked: {sorted(methods)}")


def suite_system_gestures(probe_bin: Path, selftest_bin: Path):
    print("\n=== Suite 5: Unlocked Desktop Live Dock & NotificationCenter Verification ===", flush=True)

    # 1. Mission Control (3-finger vertical up)
    before = window_snapshot(probe_bin)
    subprocess.run([str(selftest_bin), "inject-system", "mission-control"], check=True, timeout=5)
    time.sleep(0.55)
    during = window_snapshot(probe_bin)
    subprocess.run([str(selftest_bin), "inject-system", "escape"], check=True, timeout=5)
    time.sleep(0.45)
    changed_mc = (during["dock_count"] != before["dock_count"]) or (during["dock_windows"] != before["dock_windows"])
    assert changed_mc, f"Mission Control did not alter Dock windows! before={before['dock_count']} during={during['dock_count']}"
    print(f"  PASS: Mission Control (Dock windows {before['dock_count']} -> {during['dock_count']}, dismissed cleanly)")

    # 2. Show Desktop (4/5-finger pinch spread)
    before_sd = window_snapshot(probe_bin)
    subprocess.run([str(selftest_bin), "inject-system", "show-desktop"], check=True, timeout=5)
    time.sleep(0.55)
    during_sd = window_snapshot(probe_bin)
    subprocess.run([str(selftest_bin), "inject-system", "escape"], check=True, timeout=5)
    time.sleep(0.45)
    changed_sd = (
        during_sd["dock_windows"] != before_sd["dock_windows"]
        or during_sd["normal_windows"] != before_sd["normal_windows"]
    )
    assert changed_sd, "Show Desktop did not shift normal/Dock windows!"
    print("  PASS: Show Desktop (4/5-finger spread observable window shift, dismissed cleanly)")

    # 3. Notification Center (native IOHIDEvent flavor=1)
    before_nc = window_snapshot(probe_bin)
    subprocess.run([str(selftest_bin), "inject-system", "notification-center"], check=True, timeout=5)
    time.sleep(0.55)
    during_nc = window_snapshot(probe_bin)
    subprocess.run([str(selftest_bin), "inject-system", "notification-center"], check=True, timeout=5)
    time.sleep(0.45)
    changed_nc = (during_nc["nc_count"] != before_nc["nc_count"]) or (during_nc["nc_windows"] != before_nc["nc_windows"])
    assert changed_nc, f"Notification Center did not toggle! before={before_nc['nc_count']} during={during_nc['nc_count']}"
    print(f"  PASS: Notification Center (NC windows {before_nc['nc_count']} -> {during_nc['nc_count']}, toggled back)")


def main() -> int:
    if sys.platform != "darwin":
        print("Skipping: test-macos-driver.py only runs on macOS")
        return 0

    parser = argparse.ArgumentParser(description="Automated real-macOS driver self-test")
    parser.add_argument(
        "--live-desktop",
        action="store_true",
        help="Also run unlocked-desktop NSWindow/NSView responder verification",
    )
    parser.add_argument(
        "--system-gestures",
        action="store_true",
        help="Also run unlocked-desktop Dock & NotificationCenter state verification",
    )
    args = parser.parse_args()

    probe_bin = compile_swift_probe()
    selftest_bin = build_selftest_binary()

    env = inspect_env(probe_bin)
    print(
        f"[env] ax={env['ax_trusted']} listen={env['listen_trusted']} post={env['post_trusted']} "
        f"screen_locked={env['screen_locked']} display={int(env['main_display_w'])}x{int(env['main_display_h'])}",
        flush=True,
    )
    if not (env["ax_trusted"] and env["listen_trusted"] and env["post_trusted"]):
        print(
            "ERROR: macOS Accessibility / Input Monitoring permissions are required for live driver tests.",
            file=sys.stderr,
        )
        return 2

    suite_tap_matrix(probe_bin, selftest_bin)
    suite_appkit_pid(probe_bin, selftest_bin)
    suite_hook_swallow(selftest_bin)

    if args.live_desktop or args.system_gestures:
        if inspect_env(probe_bin)["screen_locked"]:
            print(
                "\n[skip] Screen is currently locked (CGSSessionScreenIsLocked=1); "
                "unlock macOS to run --live-desktop / --system-gestures suites.",
                flush=True,
            )
            return 77
        else:
            if args.live_desktop:
                suite_live_desktop_nsview(probe_bin, selftest_bin)
            if args.system_gestures:
                suite_system_gestures(probe_bin, selftest_bin)

    print("\nALL REQUESTED MACOS DRIVER SELF-TESTS PASSED!", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
