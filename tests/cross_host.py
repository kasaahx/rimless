"""Drive two isolated macOS and Windows daemons across a private network."""

import argparse
import contextlib
import hashlib
import ipaddress
import json
import queue
import re
import secrets
import socket
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

from integration.clipboard import png_fixture
from integration.reconnect import WINDOWS, expect_control, launch_peer, rpc, wait_for
from run import ROOT, observe

BINARY = ROOT / "target/debug" / ("rimless.exe" if WINDOWS else "rimless")
MOVE = {"MouseMoveRel": {"dx": 5, "dy": 0}}
KEY = {"Key": {"key": {"Code": "ShiftLeft"}, "state": "Pressed"}}
BUTTON = {"MouseButton": {"button": "Left", "state": "Pressed"}}


def fixture(kind, src):
    text = f"跨屏 {src} 👩🏽‍💻\né"
    if kind == "text":
        return {"Text": text}, {"text": text.encode()}
    if kind == "html":
        html = f"<b>{text}</b>"
        return {"Html": [html, text]}, {"html": html.encode(), "text": text.encode()}
    if kind == "png":
        png = png_fixture(src)
        return {"Png": list(png)}, {"png": png}
    assert kind == "file"
    return "File", {"file": bytes(range(256)) * 4096 + bytes([src])}


class Endpoint:
    child = None

    def __init__(self, root):
        self.home = Path(root) / "peer"
        if b"--virtual-input" not in subprocess.check_output(
            [BINARY, "start", "--help"], timeout=10
        ):
            raise RuntimeError("virtual-only build required")

    def stop(self):
        if self.child is not None:
            self.child.kill()
            self.child.wait(timeout=5)
            self.child.stdin.close()
            self.child = None

    def start(self, address, code, initial, listener):
        assert self.child is None
        args = ["--no-lan", "--peer", address] if not listener else ["--bind", address]
        if initial:
            args.append("--yes")
        self.events = queue.Queue()
        self.board = queue.Queue()
        self.child = launch_peer(
            BINARY,
            code,
            self.home,
            "start",
            "--no-awdl",
            *args,
            virtual_os="windows" if WINDOWS else "macos",
            clipboard=True,
        )
        threading.Thread(
            target=observe,
            args=(self.child.stdout, self.events, self.board),
            daemon=True,
        ).start()
        return [sys.platform, hashlib.sha256(BINARY.read_bytes()).hexdigest()]

    def status(self, online):
        with contextlib.redirect_stdout(sys.stderr):
            state = wait_for(self.home, online, 25)
        if not online:
            expect_control(self.home, "local")
            return
        assert state["capture_active"] and state["kvm_enabled"]
        (peer,) = state["peers"]
        return [
            state["host_id"],
            peer["host_id"],
            peer["remote_addr"],
            peer["transport"],
            peer["os"],
        ]

    def switch(self, target):
        rpc(self.home, "switch_host", target_host_id=target)

    def control(self, state):
        expect_control(self.home, state)

    def udp_sent(self):
        return rpc(self.home)["peers"][0]["udp_datagrams_sent"]

    def write(self, data):
        self.child.stdin.write(data + b"\n")
        self.child.stdin.flush()

    def press(self):
        for event in [MOVE, KEY, BUTTON]:
            self.write(json.dumps([event, None]).encode())

    def received(self):
        # Motion can race the ordered key/button stream across transports.
        moved = False
        pressed = 0
        deadline = time.monotonic() + 5
        while not moved or pressed < 2:
            event, sender, keys, buttons = self.events.get(
                timeout=max(0, deadline - time.monotonic())
            )
            if "MouseMoveAbs" in event:
                continue
            assert sender == ("MacOS" if WINDOWS else "Windows")
            if event == MOVE:
                assert not moved
                moved = True
            else:
                assert pressed < 2 and event == (KEY, BUTTON)[pressed], event
                pressed += 1
            assert (keys, buttons) == ((0, 0), (1, 0), (1, 1))[pressed]

    def released(self):
        pending = {"Key": KEY["Key"], "MouseButton": BUTTON["MouseButton"]}
        while pending:
            event, _, keys, buttons = self.events.get(timeout=5)
            if "MouseMoveAbs" in event:
                continue
            kind = next(iter(event))
            assert event[kind] == dict(pending.pop(kind), state="Released")
        assert (keys, buttons) == (0, 0)

    def share(self, peer, incoming):
        rpc(
            self.home,
            "set_incoming_file_sharing" if incoming else "set_file_sharing",
            host_id=peer,
            enabled=True,
        )

    def clipboard(self, kind, src, expected=None):
        local = expected is None
        request, data = fixture(kind, src)
        # zlib versions can encode the same pixels differently. Compare against
        # bytes from the sender, not a second encoding on the receiving OS.
        if local:
            expected = {k: hashlib.sha256(v).hexdigest() for k, v in data.items()}
        name = "测试-file.bin"
        if local:
            if kind == "file":
                (self.home / name).write_bytes(data["file"])
            self.write(b"COPY " + json.dumps(request).encode())
        result = self.board.get(timeout=15)
        assert result["origin"] == ("local" if local else "remote")
        for key in ("html", "text", "png"):
            assert result[key] == expected.get(key), (kind, key)
        assert result["files"] == int(kind == "file")
        if not local and kind == "file":
            assert (self.home / "Downloads" / "Rimless" / name).read_bytes() == data[
                "file"
            ]

        return expected

    def quiet(self):
        assert self.board.empty()


def agent():
    assert WINDOWS
    with tempfile.TemporaryDirectory() as root:
        ep = Endpoint(root)
        try:
            for line in sys.stdin:
                method, *args = json.loads(line)
                if method.startswith("_") or method not in vars(Endpoint):
                    raise ValueError("unknown command")
                print(json.dumps(getattr(ep, method)(*args)), flush=True)
        finally:
            ep.stop()


def exercise(call, address, expected, cycles, record, listener):
    code = str(100000 + secrets.randbelow(900000))
    builds = [None, None]
    for i in (listener, 1 - listener):
        builds[i] = call(i, "start", address, code, True, i == listener)
    assert [b[0] for b in builds] == ["darwin", "win32"]
    record("builds", hashes=[b[1] for b in builds])

    def connected():
        states = [call(i, "status", True) for i in range(2)]
        ids = [s[0] for s in states]
        assert ids[0] != ids[1] and [s[1] for s in states] == ids[::-1]
        assert [s[4] for s in states] == ["Windows", "MacOS"]
        assert [s[2].rsplit(":", 1)[0] for s in states] == expected
        record("connected", transport=[s[3] for s in states])
        return ids

    ids = connected()

    def cycle(src, crash=False):
        dst = 1 - src
        call(src, "switch", ids[dst])
        call(src, "control", "sending")
        call(dst, "control", "receiving")
        before = call(src, "udp_sent")
        call(src, "press")
        call(dst, "received")
        delta = call(src, "udp_sent") - before
        if crash:
            call(src, "stop")
            call(dst, "status", False)
        else:
            call(src, "switch", ids[src])
            for i in range(2):
                call(i, "control", "local")
        call(dst, "released")
        if crash:
            call(src, "start", address, code, False, src == listener)
            assert connected() == ids
        record("restart" if crash else "handoff", source=src, udp_sent=delta)

    for _ in range(cycles):
        for src in range(2):
            cycle(src)
    for kind in ["text", "html", "png", "file"]:
        for src in range(2):
            dst = 1 - src
            if kind == "file":
                call(src, "share", ids[dst], False)
                call(dst, "share", ids[src], True)
                time.sleep(0.4)
            digests = call(src, "clipboard", kind, src)
            call(dst, "clipboard", kind, src, digests)
            time.sleep(0.3)
            for i in range(2):
                call(i, "quiet")
            record(kind, source=src)
    for src in [1, 0]:
        cycle(src, True)
        cycle(src)


def main():
    if not __debug__:
        raise RuntimeError("assertions required")
    if sys.argv[1:] == ["--agent"]:
        return agent()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host")
    parser.add_argument("folder")
    parser.add_argument("--cycles", type=int, default=5)
    parser.add_argument("--addresses", nargs=2, metavar=("MAC", "WINDOWS"))
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--tunnel", action="store_true")
    mode.add_argument("--windows-listen", action="store_true")
    args = parser.parse_args()
    if (
        sys.platform != "darwin"
        or not re.fullmatch(r"[\w.-]+", args.folder)
        or args.folder.startswith(".")
        or args.cycles < 1
    ):
        parser.error(
            "requires macOS, a Windows TEMP subdirectory name and positive cycles"
        )
    ssh = ["ssh", "-T", "-oBatchMode=yes", "-oConnectTimeout=8", "--", args.host]
    local, _, remote, _ = subprocess.check_output(
        [*ssh, "$env:SSH_CONNECTION"], timeout=15, text=True
    ).split()
    if args.addresses:
        if args.tunnel:
            parser.error("--addresses requires a direct connection")
        local, remote = args.addresses
    for ip in (local, remote):
        addr = ipaddress.IPv4Address(ip)
        if addr.is_global or addr.is_loopback or addr.is_unspecified:
            parser.error("private direct SSH required")
    if args.tunnel:
        local = remote = "127.0.0.1"
    with socket.socket() as s:
        s.bind((local, 0))
        address = f"{remote if args.windows_listen else local}:{s.getsockname()[1]}"
    if args.tunnel:
        ssh[1:1] = ["-oExitOnForwardFailure=yes", "-R", f"{address}:{address}"]
    cmd = f'Set-Location -ErrorAction Stop "$env:TEMP/{args.folder}"; $py=uv python find --offline 3.13; & $py -u tests/cross_host.py --agent'
    out = ROOT / "target/stability" / secrets.token_hex(6)
    out.mkdir(parents=True)
    print(out, flush=True)
    start = time.monotonic()
    with (
        tempfile.TemporaryDirectory(dir="/tmp") as root,
        (out / "events.jsonl").open("w") as log,
    ):
        ep = Endpoint(root)
        proc = subprocess.Popen(
            [*ssh, cmd], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
        )
        replies = queue.Queue()

        def read():
            for line in proc.stdout:
                replies.put(line)
            replies.put(None)

        threading.Thread(target=read, daemon=True).start()

        def call(i, method, *params):
            if not i:
                return getattr(ep, method)(*params)
            print(json.dumps([method, *params]), file=proc.stdin, flush=True)
            line = replies.get(timeout=35)
            if not line:
                raise RuntimeError(f"Windows agent exited during {method}")
            return json.loads(line)

        def record(action, **fields):
            print(
                json.dumps(dict(action=action, t=time.monotonic() - start, **fields)),
                file=log,
                flush=True,
            )
            print(action, fields, flush=True)

        try:
            record("route", tunnel=args.tunnel, windows_listener=args.windows_listen)
            exercise(
                call,
                address,
                [remote, local],
                args.cycles,
                record,
                int(args.windows_listen),
            )
            call(1, "stop")
        except Exception as error:
            record("FAIL", error=type(error).__name__)
            raise
        finally:
            ep.stop()
            proc.stdin.close()
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
        assert proc.returncode == 0
        record("PASS")


if __name__ == "__main__":
    main()
