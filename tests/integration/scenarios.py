"""Cross-device scenarios over real virtual-only daemon sessions."""

import queue
import time

from .reconnect import expect_control, rpc, wait_for, wait_for_offer

ACTIONS = ("busy_file", "tcp_jitter", "three_hosts")
CASES = [(i, a) for a in ACTIONS[:2] for i in range(2)] + [(1, "three_hosts")]


def until(check, timeout=15):
    deadline = time.monotonic() + timeout
    while not check():
        if time.monotonic() >= deadline:
            raise TimeoutError(check.__name__)
        time.sleep(0.01)


def cycle(lab, src, dst):
    lab.switch(src, dst)
    held = lab.press(src, dst)
    lab.recall(src)
    lab.released(dst, *held)


def handoffs(lab):
    # Two separate clients share a hub. Only the first leg uses the TCP relay.
    if len(lab.homes) == 2:
        lab.homes.append(lab.homes[0].parent / "mac2")
        lab.boards.append(queue.Queue())
        lab.launch(2, True)
        lab.ids.append(wait_for(lab.homes[2], True)["host_id"])
    assert len(set(lab.ids)) == 3

    def both_online():
        return {p["host_id"] for p in rpc(lab.homes[1])["peers"]} == {
            lab.ids[0],
            lab.ids[2],
        }

    until(both_online)
    for _ in range(5):
        for src, dst in [(1, 0), (1, 2), (0, 1), (2, 1)]:
            cycle(lab, src, dst)
            idle = 3 - src - dst
            # Returning locally may reposition the cursor with no remote sender.
            while not lab.outputs[idle].empty():
                event, sender, keys, buttons = lab.outputs[idle].get_nowait()
                assert (
                    "MouseMoveAbs" in event
                    and sender is None
                    and (keys, buttons) == (0, 0)
                ), (idle, event, sender)
    for previous, target in [(0, 2), (2, 0)]:
        lab.switch(1, previous)
        held = lab.press(1, previous)
        lab.switch(1, target)
        expect_control(lab.homes[previous], "local")
        lab.released(previous, *held)
        held = lab.press(1, target)
        lab.recall(1)
        lab.released(target, *held)
    # A second controller takes over while the first is still holding input.
    for previous, challenger in [(0, 2), (2, 0)]:
        lab.switch(previous, 1)
        held = lab.press(previous, 1)
        lab.switch(challenger, 1)
        expect_control(lab.homes[previous], "local")
        lab.released(1, *held)
        held = lab.press(challenger, 1)
        lab.recall(challenger)
        lab.released(1, *held)
    assert both_online()
    return {"cycles": 20, "direct_switches": 2, "takeovers": 2}


def transfer(lab, src, dst):
    a, b = lab.homes[src], lab.homes[dst]
    payload = a / "busy.bin"
    if not payload.exists():
        payload.write_bytes(bytes(range(256)) * 65536)
    saved = b / "Downloads/Rimless" / payload.name
    lab.switch(src, dst)
    rpc(a, "send_file", target_host_id=lab.ids[dst], path=str(payload))
    offer = wait_for_offer(b)
    lab.relay.delays = (0.005,)
    start = lab.relay.forwarded
    rpc(b, "accept_incoming_file", **offer)
    lab.phase = "transfer_start"
    until(lambda: lab.relay.forwarded - start >= 1024 * 1024)
    lab.phase = "concurrent_input"
    held = lab.press(src, dst)
    lab.recall(src)
    lab.released(dst, *held)
    forwarded = lab.relay.forwarded - start
    assert forwarded < payload.stat().st_size and not saved.exists(), (
        "input queued behind entire file"
    )
    lab.phase = "transfer_confirmation"

    def completed():
        return saved.exists() and any(
            f["transfer_id"] == offer["transfer_id"] and f["status"] == "completed"
            for f in rpc(a)["recent_transfers"]
        )

    until(completed)
    if lab.clip:
        assert lab.boards[dst].get(timeout=5) == {
            "origin": "remote",
            "files": 1,
            "text": None,
            "html": None,
            "png": None,
        }
    assert saved.read_bytes() == payload.read_bytes()
    saved.unlink()
    return {"bytes_at_release": forwarded, "file_bytes": payload.stat().st_size}


def probe(lab, src, action):
    lab.phase = action
    start = time.monotonic()
    try:
        if action == "three_hosts":
            details = handoffs(lab)
        elif action == "busy_file":
            details = transfer(lab, src, 1 - src)
        else:
            lab.relay.delays = (0.001, 0.04, 0.005, 0.08, 0.002)
            before = lab.relay.delayed
            for _ in range(5):
                cycle(lab, src, 1 - src)
            count = lab.relay.delayed - before
            assert count >= 20
            details = {"cycles": 5, "delayed_reads": count}
        return {
            "action": action,
            "source": src,
            "elapsed": time.monotonic() - start,
            **details,
        }
    finally:
        lab.relay.delays = ()
