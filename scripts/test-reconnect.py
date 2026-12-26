"""Test isolated daemon restarts on macOS and Windows using loopback only."""

import json
import os
from pathlib import Path
import secrets
import signal
import socket
import subprocess
import sys
import tempfile
import time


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


def running_in_windows_service_session():
    # A switch can warp the cursor even with input capture disabled.
    # Exercise real handoffs only on an isolated, noninteractive Windows desktop.
    if not WINDOWS:
        return False
    import ctypes
    session = ctypes.c_uint()
    return bool(ctypes.windll.kernel32.ProcessIdToSessionId(
        os.getpid(), ctypes.byref(session)
    )) and session.value == 0


def expect_control(home, expected):
    until = time.monotonic() + 3
    while time.monotonic() < until:
        if rpc(home)["control_state"] == expected:
            return
        time.sleep(.01)
    raise TimeoutError(f"{home.name} did not enter {expected}")


def exercise(binary, root):
    a, b = root / "sender", root / "receiver"
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        address = f"127.0.0.1:{sock.getsockname()[1]}"
    code = str(100000 + secrets.randbelow(900000))
    children = []

    def launch(home, *args):
        home.mkdir(exist_ok=True)
        proc = subprocess.Popen(
            [binary, "--socket", endpoint(home), "--config", home / "rimless/config.json",
             *args, "--no-kvm", "--no-clipboard", "--pair-code", code],
            env=dict(os.environ, HOME=str(home), USERPROFILE=str(home), APPDATA=str(home),
                     XDG_CONFIG_HOME=str(home)),
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        children.append(proc)
        return proc

    def listen():
        return launch(b, "serve", "--transport", "ip", "--bind", address)

    def dial(*args):
        return launch(a, "start", "--no-lan", "--no-awdl", "--peer", address, *args)

    try:
        receiver = listen()
        sender = dial("--yes")
        first = wait_for(a, True)
        peer = first["peers"][0]["host_id"]
        assert not first["auto_send_files"] and not first["auto_file_peers"]
        # Manual transfers must still work without either clipboard switch.
        payload = a / "probe.bin"
        payload.write_bytes(secrets.token_bytes(260000))
        received = b / "Downloads/Rimless" / payload.name
        rpc(a, "send_file", target_host_id=peer, path=str(payload))
        for _ in range(50):
            if received.exists():
                break
            time.sleep(.1)
        assert received.read_bytes() == payload.read_bytes()
        rpc(a, "set_gesture_mode", mode="multitouch")
        assert rpc(a, "set_gesture_mode", mode="off")["gesture_mode"] == "off"
        rpc(a, "set_safety", clipboard_enabled=False, edge_push_px=11)
        rpc(a, "set_file_sharing", host_id="unpaired", enabled=True, expect_error=True)
        rpc(a, "set_file_sharing", host_id=peer, enabled=True)
        rpc(a, "set_file_sharing", host_id=None, enabled=True)
        rpc(a, "set_paused", paused=True)
        rpc(a, "switch_host", target_host_id=peer, expect_error=True)
        rpc(a, "send_file", target_host_id=peer, path=str(payload), expect_error=True)
        assert rpc(a)["paused"]
        settings = json.loads((a / "rimless/config.json").read_text())
        sender.kill()
        sender.wait(timeout=5)
        sender = dial()  # no --yes, trust must have survived the crash
        saved = wait_for(a, True)
        assert saved["host_id"] == first["host_id"] and saved["gesture_mode"] == "off"
        assert saved["paused"] and saved["edge_push_px"] == 11
        assert saved["auto_file_peers"] == [peer] and saved["auto_send_files"]
        assert not saved["clipboard_enabled"]
        assert settings == json.loads((a / "rimless/config.json").read_text())
        assert not rpc(a, "set_paused", paused=False)["paused"]
        if running_in_windows_service_session():
            for i in range(100):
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
            print("PASS: 100 interprocess handoffs with 20 pause returns")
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
        for _ in range(3):
            receiver.kill()
            receiver.wait(timeout=5)
            wait_for(a, False)
            expect_control(a, "local")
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
