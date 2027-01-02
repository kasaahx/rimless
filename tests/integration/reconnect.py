"""Test isolated daemon restarts on macOS and Windows using loopback only."""

import json
import os
import secrets
import signal
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

WINDOWS = sys.platform == "win32"


def endpoint(home):
    if WINDOWS:
        return rf"\\.\pipe\rimless-{home.parent.name}-{home.name}"
    return str(home / "rimless/rimless.sock")


def rpc(home, method="status", expect_error=False, **params):
    payload = json.dumps(dict(method=method, **params)).encode() + b"\n"
    if WINDOWS:
        with open(endpoint(home), "r+b", buffering=0) as pipe:
            pipe.write(payload)
            reply = json.loads(pipe.readline())
    else:
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(2)
            client.connect(endpoint(home))
            client.sendall(payload)
            with client.makefile("rb") as stream:
                reply = json.loads(stream.readline())
    if expect_error:
        assert reply["status"] == "error", method
        return
    if reply["status"] != "ok":
        raise RuntimeError(reply.get("message", method))
    return reply.get("snapshot")


def wait_for(home, expected, timeout=15):
    start = time.monotonic()
    while time.monotonic() - start < timeout:
        try:
            state = rpc(home)
            if state and state["connected"] == expected:
                print("connected" if expected else "disconnected",
                      f"after {time.monotonic()-start:.2f}s", flush=True)
                return state
        except (OSError, ValueError):
            pass
        time.sleep(.1)
    raise TimeoutError(f"{home.name} did not reach connected={expected}")


def verify_reports(binary, home, code):
    base = [binary, "--socket", endpoint(home), "--config", home / "rimless/config.json"]
    protocol = rpc(home)["protocol_version"]
    for args in (["diagnose", "--json"], ["diagnostics"]):
        raw = subprocess.check_output([*base, *args], timeout=10, stderr=subprocess.DEVNULL)
        report = json.loads(raw)
        status = report["daemon_status" if args[0] == "diagnose" else "snapshot"]
        assert status["connected"] and status["peer_count"] == 1
        assert status["protocol_version"] == protocol and status["pending_file_count"] == 1
        forbidden = {"pair_code", "host_id", "host_name", "peer_host_id", "fingerprint",
                     "key_fingerprint", "sas_code", "config_path", "socket_path", "logs",
                     "file_name", "saved_path", "manual_peers", "display_id", "interface_name"}
        def check(value, forbidden=forbidden):
            if isinstance(value, dict):
                assert not forbidden.intersection(value), "private field in report"
                for item in value.values():
                    check(item)
            elif isinstance(value, list):
                for item in value:
                    check(item)
            elif isinstance(value, str):
                assert all(token not in value for token in [code, "private-probe", "127.0.0.1", str(home)])
        check(report)
    print("PASS: diagnostic exports exclude private fields and live file metadata")


def wait_for_offer(home):
    for _ in range(100):
        offers = rpc(home)["pending_incoming_files"]
        if offers:
            assert len(offers) == 1
            return {"peer_host_id": offers[0]["peer_host_id"], "transfer_id": offers[0]["transfer_id"]}
        time.sleep(.05)
    raise TimeoutError("no file offer")


def expect_control(home, expected, timeout=10):
    until = time.monotonic() + timeout
    last = None
    while time.monotonic() < until:
        last = rpc(home)["control_state"]
        if last == expected:
            return
        time.sleep(.01)
    raise TimeoutError(f"{home.name} did not enter {expected} (last={last!r})")


def launch_peer(binary, code, home, *args, virtual_os=None, udp_port=None, clipboard=False):
    home.mkdir(exist_ok=True)
    clip_args = ["--clipboard-poll-ms", "100"] if clipboard and virtual_os else ["--no-clipboard"]
    env = dict(os.environ, HOME=str(home), USERPROFILE=str(home), APPDATA=str(home),
               XDG_CONFIG_HOME=str(home), RIMLESS_TEST_OS=virtual_os or "macos")
    env.pop("RIMLESS_TEST_UDP_PORT", None)
    if udp_port:
        env["RIMLESS_TEST_UDP_PORT"] = str(udp_port)
    return subprocess.Popen(
        [binary, "--socket", endpoint(home), "--config", home / "rimless/config.json",
         *args, "--virtual-input" if virtual_os else "--no-kvm", *clip_args, "--pair-code", code],
        env=env,
        stdin=subprocess.PIPE if virtual_os else subprocess.DEVNULL,
        stdout=subprocess.PIPE if virtual_os else subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )


def exercise(binary, root):
    # Surface startup failures before waiting for an IPC endpoint that never appears.
    subprocess.run([binary, "--version"], check=True, timeout=10)
    a, b = root / "sender", root / "receiver"
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        address = f"127.0.0.1:{sock.getsockname()[1]}"
    code = str(100000 + secrets.randbelow(900000))
    children = []

    def launch(home, *args):
        proc = launch_peer(binary, code, home, *args)
        children.append(proc)
        return proc

    def listen():
        # Both sides must use the mesh handshake. Bind only to loopback, without discovery.
        return launch(b, "start", "--no-awdl", "--bind", address, "--yes")

    def dial(*args):
        return launch(a, "start", "--no-lan", "--no-awdl", "--peer", address, *args)

    def check_manual_dial():
        # Use separate identities so this exercise cannot pre-trust the main test pair.
        client, server = root / "manual-client", root / "manual-server"
        left = launch(client, "start", "--no-lan", "--no-awdl", "--yes")
        right = launch(server, "start", "--no-awdl", "--bind", address, "--yes")
        try:
            wait_for(client, False)
            wait_for(server, False)
            settings = client / "rimless/config.json"
            before = settings.read_bytes()
            rpc(client, "connect_peer", addr="host:70000", expect_error=True)
            rpc(client, "connect_peer", addr=address, pair_code="invalid!", expect_error=True)
            assert settings.read_bytes() == before
            remote_code = "Ab" + code[:4]
            rpc(server, "set_pair_code", pair_code=remote_code)
            with socket.socket() as stalled:
                stalled.bind(("127.0.0.1", 0))
                stalled.listen()
                stalled.settimeout(5)
                slow = f"127.0.0.1:{stalled.getsockname()[1]}"
                rpc(client, "connect_peer", addr=slow)
                with stalled.accept()[0]:
                    rpc(client, "connect_peer", addr=address,
                        pair_code=remote_code[:2] + "-" + remote_code[2:4] + " " + remote_code[4:])
                    wait_for(client, True)
                # The old handshake now fails after the second one succeeded.
                time.sleep(.3)
                assert not rpc(client).get("manual_dial_issue")
                rpc(client, "remove_direct_addr", addr=slow)
                assert slow not in rpc(client)["manual_peers"]
            print("PASS: invalid input rollback, mixed-case pairing and out-of-order dials")
        finally:
            for child in [left, right]:
                if child.poll() is None:
                    child.kill()
                child.wait(timeout=5)

    try:
        check_manual_dial()
        receiver = listen()
        sender = dial("--yes")
        first = wait_for(a, True)
        peer = first["peers"][0]["host_id"]
        assert not first["auto_file_peers"]
        # Manual transfers must still work without either clipboard switch.
        payload = a / "private-probe.bin"
        payload.write_bytes(secrets.token_bytes(260000))
        received = b / "Downloads/Rimless" / payload.name
        rpc(a, "send_file", target_host_id=peer, path=str(payload))
        declined = wait_for_offer(b)
        assert not received.exists()
        verify_reports(binary, b, code)
        rpc(b, "reject_incoming_file", **declined)
        assert not received.exists() and not rpc(b)["pending_incoming_files"]
        rpc(b, "accept_incoming_file", **declined, expect_error=True)
        rpc(a, "send_file", target_host_id=peer, path=str(payload))
        offer = wait_for_offer(b)
        assert offer != declined and not received.exists()
        rpc(b, "accept_incoming_file", **offer)
        for _ in range(100):
            if received.exists() and any(
                f["transfer_id"] == offer["transfer_id"] and f["status"] == "completed"
                for f in rpc(a)["recent_transfers"]
            ):
                break
            time.sleep(.05)
        else:
            raise TimeoutError("sender did not receive save confirmation")
        assert received.read_bytes() == payload.read_bytes()
        rpc(a, "set_gesture_mode", mode="shortcut")
        assert rpc(a, "set_gesture_mode", mode="off")["gesture_mode"] == "off"
        rpc(a, "set_safety", clipboard_mode="off", edge_push_px=11)
        rpc(a, "set_ui_prefs", locale="en", theme="dark", check_updates=True)
        rpc(a, "set_file_sharing", host_id="unpaired", enabled=True, expect_error=True)
        rpc(a, "set_file_sharing", host_id=peer, enabled=True)
        rpc(a, "set_file_sharing", host_id=None, enabled=True)
        rpc(a, "set_paused", paused=True)
        rpc(a, "switch_host", target_host_id=peer, expect_error=True)
        rpc(a, "send_file", target_host_id=peer, path=str(payload), expect_error=True)
        assert rpc(a)["paused"]
        settings = json.loads((a / "rimless/config.json").read_text())
        assert settings["schema_version"] == 1
        assert "private_key_hex" not in settings and (a / "rimless/identity.json").exists()
        sender.kill()
        sender.wait(timeout=5)
        sender = dial()  # no --yes, trust must have survived the crash
        saved = wait_for(a, True)
        assert saved["host_id"] == first["host_id"] and saved["gesture_mode"] == "off"
        assert saved["paused"] and saved["edge_push_px"] == 11
        assert saved["auto_file_peers"] == [peer]
        assert saved["clipboard_mode"] == "off"
        assert saved["ui"] == {"locale": "en", "theme": "dark", "check_updates": True}
        assert settings == json.loads((a / "rimless/config.json").read_text())
        assert not rpc(a, "set_paused", paused=False)["paused"]
        # Refuse to drive old daemons that can warp the real cursor even with --no-kvm.
        assert saved.get("kvm_enabled") is False and rpc(b).get("kvm_enabled") is False
        assert not saved["capture_active"] and not rpc(b)["capture_active"]
        for i in range(500):
            rpc(a, "switch_host", target_host_id=peer)
            expect_control(a, "sending")
            expect_control(b, "receiving")
            if i % 10 < 2:
                side = a if i % 10 == 0 else b
                rpc(side, "set_paused", paused=True)
                expect_control(a, "local")
                expect_control(b, "local")
                rpc(side, "set_paused", paused=False)
            else:
                rpc(a, "switch_host", target_host_id=first["host_id"])
                expect_control(a, "local")
                expect_control(b, "local")
        print("PASS: 500 interprocess handoffs with 100 pause returns")
        rpc(a, "switch_host", target_host_id=peer)
        expect_control(b, "receiving")
        sender.kill()
        sender.wait(timeout=5)
        wait_for(b, False)
        expect_control(b, "local")
        sender = dial()
        wait_for(a, True)
        rpc(a, "switch_host", target_host_id=peer)
        expect_control(b, "receiving")
        for attempt in range(3):
            receiver.kill()
            receiver.wait(timeout=5)
            wait_for(a, False)
            expect_control(a, "local")
            if attempt == 0:
                # Leave the port closed through a retry. Background failures stay out of the UI.
                time.sleep(4)
                offline = rpc(a)
                assert not offline["connected"] and not offline.get("manual_dial_issue")
            receiver = listen()
            assert wait_for(a, True)["peers"][0]["host_id"] == peer
        if not WINDOWS:
            receiver.send_signal(signal.SIGSTOP)
            wait_for(a, False)
            receiver.send_signal(signal.SIGCONT)
            assert wait_for(a, True, 25)["peers"][0]["host_id"] == peer
            print("PASS: stale peer evicted and reconnected after suspension")
        assert not rpc(a, "set_file_sharing", host_id=peer, enabled=False)["auto_file_peers"]
        assert len(list(received.parent.iterdir())) == 1
        rpc(a, "set_display_origins", expect_error=True, origins=[
            {"host_id": peer, "display_id": "unplugged", "origin_mm": {"x": 0, "y": 0}}
        ])
        if not WINDOWS:
            config = a / "rimless/config.json"
            original = config.read_bytes()
            before_ro = rpc(a)
            config.chmod(0o400)
            try:
                # Every persistent config IPC must report an error and avoid diverging from disk.
                rpc(a, "set_safety", edge_push_px=23, expect_error=True)
                rpc(a, "set_scroll_profiles",
                    mouse_wheel=before_ro["mouse_wheel_scroll"],
                    trackpad=before_ro["trackpad_scroll"],
                    expect_error=True)
                rpc(a, "set_gesture_rules",
                    gesture_rules=before_ro["gesture_rules"],
                    expect_error=True)
                rpc(a, "set_key_rules",
                    key_rules=before_ro["key_rules"],
                    expect_error=True)
                rpc(a, "set_hotkeys",
                    hotkeys=before_ro["hotkeys"],
                    expect_error=True)
                rpc(a, "connect_peer", addr="127.0.0.1:19999", expect_error=True)
                after_failed_saves = rpc(a)
                assert after_failed_saves["edge_push_px"] == 11
                assert "127.0.0.1:19999" not in after_failed_saves["manual_peers"]
                assert config.read_bytes() == original
                rpc(a, "revoke_peer", host_id=peer, expect_error=True)
                assert config.read_bytes() == original
                assert not rpc(a)["connected"]
            finally:
                config.chmod(0o600)
            for _ in range(100):
                if peer not in json.loads(config.read_text())["trusted_peers"]:
                    break
                time.sleep(.1)
            else:
                raise AssertionError("revocation was not persisted after write access returned")
            assert json.loads(config.read_text())["safety"]["edge_push_px"] == 11
            print("PASS: stale layout rejected, read-only settings rejected, and revocation retried")
        print("PASS: restart, trust, settings, manual file, pause and reconnect")
    finally:
        for child in children:
            if child.poll() is None:
                child.kill()
            child.wait(timeout=5)


if __name__ == "__main__":
    if sys.platform not in ("darwin", "win32") or not __debug__:
        sys.exit("Run with Python 3 on macOS or Windows without -O")
    default = "target/release/rimless.exe" if WINDOWS else "target/release/rimless"
    with tempfile.TemporaryDirectory(dir=None if WINDOWS else "/tmp") as folder:
        exercise(Path(sys.argv[1] if len(sys.argv) > 1 else default).resolve(), Path(folder))
