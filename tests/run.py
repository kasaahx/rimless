"""Run synthetic input through isolated real daemons. No OS input or clipboard."""

import argparse
import hashlib
import json
import queue
import random
import secrets
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

sys.dont_write_bytecode = True
from integration import clipboard, scenarios
from integration.reconnect import WINDOWS, expect_control, launch_peer, rpc, wait_for
from integration.relay import DatagramRelay, Relay

ROOT = Path(__file__).resolve().parents[1]
UDP_ACTIONS = ("udp_loss", "udp_reorder", "udp_fallback")
ACTIONS = (
    "return",
    "pause_source",
    "pause_target",
    "kill_source",
    "kill_target",
    "tcp_stall",
    "tcp_one_way",
)


# Keep the same two processes alive across outages. Space out bulk transfers
# so a day of testing bounds disk writes while exercising both directions.
MIXED = (
    "return",
    "clip_text",
    "pause_source",
    "clip_html",
    "tcp_jitter",
    "clip_png",
    "clip_file",
    "busy_file",
    "pause_target",
    "clip_policy",
    "tcp_stall",
    "return",
    "tcp_one_way",
    "return",
)
BLOCK_SIZE = 120


def mixed_step(index, seed, rng):
    block, slot = divmod(index, BLOCK_SIZE)
    if slot < len(MIXED):
        return (block + seed + slot) % 2, MIXED[slot]
    return rng.randrange(2), rng.choice(ACTIONS[:3])


def observe(stream, events, board):
    with stream:
        for line in stream:
            if line.startswith(b"RIMLESS_CLIPBOARD "):
                board.put(json.loads(line.split(b" ", 1)[1]))
            if line.startswith(b"RIMLESS_OUTPUT "):
                events.put(json.loads(line.split(b" ", 1)[1]))


def expect_event(events, expected, held):
    deadline = time.monotonic() + 5
    while True:
        event, sender, keys, buttons = events.get(
            timeout=max(0, deadline - time.monotonic())
        )
        if "MouseMoveAbs" in event:
            continue
        assert event == expected, (expected, event)
        assert (keys, buttons) == held, (held, keys, buttons)
        return sender


class Lab:
    def __init__(self, root, binary, udp=False, clip=False):
        self.homes = [root / name for name in ("mac", "win")]
        self.binary = binary
        self.code = str(100000 + secrets.randbelow(900000))
        self.lock = threading.Lock()
        self.closed = False
        self.peers = {}
        self.outputs = {}
        self.clip = clip
        self.boards = [queue.Queue(), queue.Queue()]
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            target = sock.getsockname()
            self.address = f"127.0.0.1:{sock.getsockname()[1]}"
        self.udp = DatagramRelay() if udp else None
        self.relay = Relay(target)
        self.phase = "startup"

    def launch(self, i, initial=False):
        args = (
            ["--bind", self.address]
            if i == 1
            else ["--no-lan", "--peer", self.relay.address if i == 0 else self.address]
        )
        if initial:
            args.append("--yes")
        with self.lock:
            if self.closed:
                raise InterruptedError
            child = launch_peer(
                self.binary,
                self.code,
                self.homes[i],
                "start",
                "--no-awdl",
                *args,
                clipboard=self.clip,
                udp_port=self.udp.port(i) if self.udp else None,
                virtual_os=("macos", "windows", "macos")[i],
            )
            self.peers[i] = child
            self.outputs[i] = events = queue.Queue()
            threading.Thread(
                target=observe, args=(child.stdout, events, self.boards[i]), daemon=True
            ).start()

    def connected(self):
        states = [wait_for(home, True, 25) for home in self.homes]
        assert [s["os"] for s in states] == ["MacOS", "Windows"]
        for s in states:
            assert s["capture_active"] and s["kvm_enabled"]
        return [s["host_id"] for s in states]

    def stop(self, i):
        child = self.peers[i]
        if child.poll() is None:
            child.kill()
        child.wait(timeout=5)
        child.stdin.close()

    def close(self):
        with self.lock:
            self.closed = True
            for i in list(self.peers):
                self.stop(i)
        self.relay.close()
        if self.udp:
            self.udp.close()

    def pause(self, victim, paused):
        # Local IPC completion precedes delivery of PeerPaused over TCP.
        state = rpc(self.homes[victim], "set_paused", paused=paused)
        assert state["paused"] == paused
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline:
            peers = rpc(self.homes[1 - victim])["peers"]
            if any(
                p["host_id"] == self.ids[victim] and p["remote_paused"] == paused
                for p in peers
            ):
                return
            time.sleep(0.01)
        raise TimeoutError(f"remote_paused did not reach {paused}")

    def switch(self, src, dst):
        self.phase = "switch"
        rpc(self.homes[src], "switch_host", target_host_id=self.ids[dst])
        expect_control(self.homes[src], "sending")
        expect_control(self.homes[dst], "receiving")

    def recall(self, src):
        rpc(self.homes[src], "switch_host", target_host_id=self.ids[src])
        for home in self.homes:
            expect_control(home, "local")

    def send(self, src, event):
        stream = self.peers[src].stdin
        stream.write(json.dumps([event, None]).encode() + b"\n")
        stream.flush()

    def udp_step(self, src, action):
        dst = 1 - src
        relay = self.udp
        self.phase = action
        start = time.monotonic()
        initial_drops = relay.dropped[src]
        if action == "udp_fallback":
            initial_drops = 0
            # Force a fresh probe round, blocking only the chosen direction.
            self.stop(0)
            self.stop(1)
            relay.close()
            self.udp = relay = DatagramRelay()
            relay.modes[src] = "drop"
            self.launch(1)
            wait_for(self.homes[1], False)
            self.launch(0)
            assert self.connected() == self.ids
            assert relay.dropped[src] > 0
        self.switch(src, dst)
        self.phase = action

        def move(dx):
            return {"MouseMoveRel": {"dx": dx, "dy": 0.0}}

        def receive(dx):
            expect_event(self.outputs[dst], move(dx), (0, 0))

        def until(predicate):
            deadline = time.monotonic() + 3
            while not predicate():
                if time.monotonic() > deadline:
                    raise TimeoutError(action)
                time.sleep(0.005)

        before = relay.forwarded[src]
        self.send(src, move(5))
        receive(5)
        if action == "udp_fallback":
            assert relay.forwarded[src] == 0
        else:
            until(lambda: relay.forwarded[src] > before)
            if action == "udp_loss":
                dropped = relay.dropped[src]
                relay.modes[src] = "drop"
                self.send(src, move(9))
                until(lambda: relay.dropped[src] > dropped)
                # A discrete event must still arrive on TCP while UDP is blocked.
                for state, count in [("Pressed", 1), ("Released", 0)]:
                    key = {"Key": {"key": {"Code": "KeyJ"}, "state": state}}
                    self.send(src, key)
                    expect_event(self.outputs[dst], key, (count, 0))
            else:
                relay.modes[src] = "swap"
                self.send(src, move(7))
                until(lambda: relay.pending[src] is not None)
                self.send(src, move(11))
                receive(11)
                receive(7)
            relay.modes[src] = "pass"
            self.send(src, move(13))
            receive(13)
        self.recall(src)
        return {
            "action": action,
            "source": src,
            "forwarded": relay.forwarded[src] - before,
            "dropped": relay.dropped[src] - initial_drops,
            "elapsed": time.monotonic() - start,
        }

    def press(self, src, dst):
        self.phase = "input"
        key = {"Key": {"key": {"Code": "ShiftLeft"}, "state": "Pressed"}}
        button = {"MouseButton": {"button": "Left", "state": "Pressed"}}
        for event, held in [(key, (1, 0)), (button, (1, 1))]:
            self.send(src, event)
            sender = expect_event(self.outputs[dst], event, held)
            assert sender == ("MacOS", "Windows", "MacOS")[src]
        return key, button

    def released(self, dst, key, button):
        pending = {"Key": key["Key"], "MouseButton": button["MouseButton"]}
        while pending:
            event, _, keys, buttons = self.outputs[dst].get(timeout=5)
            if "MouseMoveAbs" in event:
                continue
            kind = next(iter(event))
            assert kind in pending
            pressed = pending.pop(kind)
            assert event[kind] == dict(pressed, state="Released")
        assert (keys, buttons) == (0, 0)

    def step(self, src, action):
        if action in scenarios.ACTIONS:
            return scenarios.probe(self, src, action)
        if action in clipboard.ACTIONS:
            return clipboard.probe(self, src, action)
        if action in UDP_ACTIONS:
            return self.udp_step(src, action)
        dst = 1 - src
        before = self.relay.forwarded
        self.switch(src, dst)
        key, button = self.press(src, dst)
        assert self.relay.forwarded > before, "control bypassed relay"
        self.phase = action
        started = time.monotonic()
        victim = src if action.endswith("source") else dst
        crashed = action.startswith("kill")
        if action.startswith("tcp_"):
            self.relay.blocked = (
                frozenset([src]) if action == "tcp_one_way" else frozenset([0, 1])
            )
            try:
                for home in self.homes:
                    wait_for(home, False)
                    expect_control(home, "local")
            finally:
                self.relay.blocked = frozenset()
        elif crashed:
            self.stop(victim)
            wait_for(self.homes[1 - victim], False)
            expect_control(self.homes[1 - victim], "local")
        elif action.startswith("pause"):
            self.pause(victim, True)
            for home in self.homes:
                expect_control(home, "local")
            self.pause(victim, False)
        else:
            self.recall(src)
        recalled = time.monotonic()
        if action != "kill_target":
            self.phase = "release"
            self.released(dst, key, button)
        if crashed or action.startswith("tcp_"):
            self.phase = "restart"
            if crashed:
                self.launch(victim)
            assert self.connected() == self.ids
            self.switch(src, dst)
            self.recall(src)
        return {
            "action": action,
            "source": src,
            "local_confirmed_s": recalled - started,
            "recovery_s": time.monotonic() - started,
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--binary",
        type=Path,
        default=ROOT / "target/debug" / ("rimless.exe" if WINDOWS else "rimless"),
    )
    parser.add_argument("--seed", type=int, default=42)
    length = parser.add_mutually_exclusive_group()
    length.add_argument("--steps", type=int)
    length.add_argument("--duration", type=int, help="minimum wall time in seconds")
    length.add_argument("--replay", type=Path)
    length.add_argument("--complex", action="store_true")
    length.add_argument("--udp", action="store_true")
    length.add_argument("--clipboard", action="store_true")
    parser.add_argument(
        "--timeout", type=int, default=60, help="deadline per operation in seconds"
    )
    parser.add_argument(
        "--interval-ms", type=int, default=0, help="pause between generated actions"
    )
    parser.add_argument("--metrics", action="store_true")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--mixed",
        action="store_true",
        help="alternate clipboard, file, control and TCP recovery on two persistent peers",
    )
    mode.add_argument(
        "--steady",
        action="store_true",
        help="keep both processes alive without network faults",
    )
    args = parser.parse_args()
    if args.interval_ms < 0 or (
        args.interval_ms and (args.complex or args.udp or args.clipboard or args.replay)
    ):
        parser.error("--interval-ms requires generated actions and a nonnegative delay")
    interval = args.interval_ms / 1000
    if (args.steady or args.mixed) and (
        args.complex or args.udp or args.clipboard or args.replay
    ):
        parser.error("--steady and --mixed cannot be combined with a probe or replay")
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    if (
        not __debug__
        or args.timeout < 1
        or (args.steps is not None and args.steps < 1)
        or (args.duration is not None and args.duration < 1)
    ):
        parser.error("requires assertions, positive timeout and steps")
    if args.metrics:
        import psutil
    binary = args.binary.resolve()
    help_text = subprocess.check_output([binary, "start", "--help"], timeout=10)
    if b"--virtual-input" not in help_text:
        parser.error("build with --no-default-features --features virtual-driver")
    rng = random.Random(args.seed)
    if args.complex:
        actions = scenarios.CASES
    elif args.clipboard:
        actions = [(src, action) for action in clipboard.ACTIONS for src in range(2)]
    elif args.udp:
        actions = [(src, action) for action in UDP_ACTIONS for src in range(2)]
    elif args.replay:
        actions = [json.loads(line) for line in args.replay.read_text().splitlines()]
        # Keep mixed traces self-describing even when interrupted on the first step.
        args.mixed = bool(actions and str(actions[0][1]).startswith("mixed/"))
        if args.mixed:
            allowed = {"mixed/" + name for name in MIXED}
            if any(a not in allowed for _, a in actions):
                parser.error("invalid mixed trace")
            actions = [(src, a.removeprefix("mixed/")) for src, a in actions]
        if not actions or any(
            src not in (0, 1)
            or (
                action not in ACTIONS + UDP_ACTIONS + clipboard.ACTIONS
                and (src, action) not in scenarios.CASES
            )
            for src, action in actions
        ):
            parser.error("invalid action sequence")
        args.complex = actions[0][1] in scenarios.ACTIONS
        args.udp = actions[0][1] in UDP_ACTIONS
        args.clipboard = actions[0][1] in clipboard.ACTIONS
        if not args.mixed and any(
            (a in scenarios.ACTIONS) != args.complex
            or (a in UDP_ACTIONS) != args.udp
            or (a in clipboard.ACTIONS) != args.clipboard
            for _, a in actions
        ):
            parser.error("mixed probe types in replay")
    else:

        def generate():
            choices = ACTIONS[:3] if args.steady else ACTIONS
            run_start = time.monotonic()
            i = 0
            steps = args.steps or (len(MIXED) if args.mixed else 10)
            while args.duration or i < steps:
                yield (
                    mixed_step(i, args.seed, rng)
                    if args.mixed
                    else (
                        rng.randrange(2),
                        choices[i] if i < len(choices) else rng.choice(choices),
                    )
                )
                i += 1
                if args.duration:
                    remaining = args.duration - (time.monotonic() - run_start)
                    if remaining <= 0:
                        return
                    if interval:
                        time.sleep(min(interval, remaining))
                        if time.monotonic() - run_start >= args.duration:
                            return
                elif interval and i < steps:
                    time.sleep(interval)

        actions = generate()
    out = ROOT / "target/stability" / secrets.token_hex(6)
    out.mkdir(parents=True)
    print(out, flush=True)
    start = time.monotonic()
    version = subprocess.check_output(
        [binary, "--version"], text=True, timeout=10
    ).strip()
    report = {
        "version": version,
        "seed": None if args.replay else args.seed,
        "platform": sys.platform,
        "metrics": args.metrics,
        "steady": args.steady,
        "mixed": args.mixed,
        "counts": {},
        "duration": args.duration,
        "interval_ms": args.interval_ms,
        "resources": {},
        "completed": 0,
        "sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
        "result": "ERROR",
    }

    def snapshot(status):
        temp = out / "progress.tmp"
        temp.write_text(
            json.dumps(
                {**report, "result": status, "elapsed": time.monotonic() - start},
                indent=2,
            )
        )
        temp.replace(out / "progress.json")

    with tempfile.TemporaryDirectory(dir=None if WINDOWS else "/tmp") as root:
        lab = Lab(Path(root), binary, args.udp, args.clipboard or args.mixed)
        done = queue.Queue()

        def work():
            try:
                lab.launch(1, True)
                wait_for(lab.homes[1], False)
                lab.launch(0, True)
                lab.ids = lab.connected()
                with (out / "actions.jsonl").open("w") as trace:
                    for i, (src, action) in enumerate(actions):
                        name = "mixed/" + action if args.mixed else action
                        print(json.dumps([src, name]), file=trace, flush=True)
                        if args.mixed and action in clipboard.ACTIONS:
                            # After resume the first 100 ms poll establishes a new baseline.
                            # Exercise copying after that transition, including fast replays.
                            time.sleep(0.3)
                        result = lab.step(src, action)
                        done.put((i + 1, result))
                done.put(None)
            except BaseException as exc:  # noqa: BLE001 - relay worker errors to the supervisor
                done.put(exc)

        thread = threading.Thread(target=work, daemon=True)
        thread.start()
        deadline = start + args.timeout
        next_sample = start + 1
        try:
            with (out / "events.jsonl").open("w") as log:
                while True:
                    now = time.monotonic()
                    if now > deadline:
                        raise TimeoutError(lab.phase)
                    if args.metrics and now >= next_sample:
                        with lab.lock:
                            for role, child in lab.peers.items():
                                if child.poll() is not None:
                                    continue
                                try:
                                    proc = psutil.Process(child.pid)
                                    sample = {
                                        "t": now - start,
                                        "role": role,
                                        "pid": child.pid,
                                        "rss": proc.memory_info().rss,
                                        "cpu": proc.cpu_times()[:2],
                                        "threads": proc.num_threads(),
                                        "handles": proc.num_handles()
                                        if WINDOWS
                                        else proc.num_fds(),
                                    }
                                    print(json.dumps(sample), file=log, flush=True)
                                    resources = report["resources"]
                                    if resources.get(role, {}).get("pid") != child.pid:
                                        resources[role] = {
                                            "pid": child.pid,
                                            "samples": 0,
                                            "first": sample,
                                        }
                                    stats = resources[role]
                                    stats["samples"] += 1
                                    stats["latest"] = sample
                                    stats["peak_rss"] = max(
                                        stats.get("peak_rss", 0), sample["rss"]
                                    )
                                except psutil.NoSuchProcess:
                                    pass
                        snapshot("RUNNING")
                        next_sample = now + 10
                    try:
                        value = done.get(timeout=0.25)
                    except queue.Empty:
                        continue
                    if value is None:
                        break
                    if isinstance(value, BaseException):
                        raise value
                    completed, result = value
                    report["completed"] = completed
                    counts = report["counts"]
                    counts[result["action"]] = counts.get(result["action"], 0) + 1
                    deadline = time.monotonic() + args.timeout + interval
                    print(
                        json.dumps(
                            dict(
                                t=time.monotonic() - start,
                                completed=completed,
                                **result,
                            )
                        ),
                        file=log,
                        flush=True,
                    )
            report["result"] = "PASS"
        except BaseException as exc:
            report["phase"] = lab.phase
            report["error"] = type(exc).__name__
            if isinstance(exc, (TimeoutError, queue.Empty)):
                report["result"] = "TIMEOUT"
            elif isinstance(exc, AssertionError):
                report["result"] = "FAIL"
            raise
        finally:
            lab.close()
            thread.join(timeout=3)
            report["elapsed"] = time.monotonic() - start
            (out / "summary.json").write_text(json.dumps(report, indent=2))
            snapshot(report["result"])
            print(report)


if __name__ == "__main__":
    main()
