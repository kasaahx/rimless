"""Probe real clipboard workers using deterministic payloads inside isolated homes."""

import hashlib
import json
import queue
import struct
import time
import zlib

from .reconnect import rpc

ACTIONS = (
    "clip_text",
    "clip_html",
    "clip_png",
    "clip_policy",
    "clip_file",
    "clip_resume",
    "clip_publish",
)


def png_fixture(src):
    def chunk(tag, data):
        return (
            struct.pack(">I", len(data))
            + tag
            + data
            + struct.pack(">I", zlib.crc32(tag + data))
        )

    # A valid 256 x 128 RGB PNG spanning four protocol chunks.
    rows = b"".join(b"\0" + bytes([(i + src) % 256]) * 768 for i in range(128))
    header = struct.pack(">IIBBBBB", 256, 128, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(rows, 0))
        + chunk(b"IEND", b"")
    )


def probe(lab, src, action):
    dst = 1 - src
    start = time.monotonic()
    lab.phase = action

    def copy(request, *, text=None, html=None, png=None, files=0, deliver=True):
        expected = {"text": None, "html": None, "png": None, "files": files}
        for kind, data in (("text", text), ("html", html), ("png", png)):
            if data is not None:
                expected[kind] = hashlib.sha256(
                    data.encode() if isinstance(data, str) else data
                ).hexdigest()
        stream = lab.peers[src].stdin
        stream.write(b"COPY " + json.dumps(request).encode() + b"\n")
        stream.flush()
        assert lab.boards[src].get(timeout=5) == {**expected, "origin": "local"}
        if deliver:
            assert lab.boards[dst].get(timeout=10) == {**expected, "origin": "remote"}
        # Cover several 100 ms polls. A duplicate, echo or blocked write fails the probe.
        for board in lab.boards:
            try:
                board.get(timeout=0.3)
            except queue.Empty:
                continue
            raise AssertionError("unexpected clipboard write")

    if action == "clip_text":
        text = f"跨屏 {src} 👩🏽‍💻\ne\u0301\tΩ"
        copy({"Text": text}, text=text)
    elif action == "clip_html":
        text = f"链接 & {src}"
        html = f"<b>链接 &amp; {src}</b>"
        copy({"Html": [html, text]}, text=text, html=html)
    elif action == "clip_png":
        png = png_fixture(src)
        copy({"Png": list(png)}, png=png)
    elif action == "clip_publish":
        for _ in range(3):
            assert rpc(lab.homes[src], "set_paused", paused=True)["paused"]
            assert not rpc(lab.homes[src], "set_paused", paused=False)["paused"]

        def clear_before_publish():
            stream = lab.peers[src].stdin
            stream.write(b'COPY "Clear"\n')
            stream.flush()
            assert lab.boards[src].get(timeout=5) == {
                "origin": "local", "text": None, "html": None, "png": None, "files": 0
            }
            time.sleep(0.18)  # Cross a 100 ms poll without another revision.

        clear_before_publish()
        text = f"published-{src}"
        copy({"PublishText": text}, text=text)
        # A pending retry must not survive a pause/resume boundary.
        clear_before_publish()
        lab.pause(src, True)
        lab.pause(src, False)
        private = f"old-revision-{src}"
        copy({"PublishText": private}, text=private, deliver=False)
    elif action == "clip_resume":
        # A copy made during pause stays private even after polling resumes.
        lab.pause(src, True)
        private = f"private-{src}"
        copy({"Text": private}, text=private, deliver=False)
        lab.pause(src, False)
        time.sleep(0.3)
        assert lab.boards[dst].empty(), "paused clipboard was exported on resume"
        # Copy right after the local IPC acknowledgement, without waiting for
        # remote pause propagation or for a clipboard poll.
        # Only recopy the private value once. Later copies must differ from
        # the current destination value to exercise a new remote write.
        for repeats, text in [(1, private), (3, f"first-{src}"), (3, f"second-{src}")]:
            for _ in range(repeats):
                assert rpc(lab.homes[src], "set_paused", paused=True)["paused"]
                assert not rpc(lab.homes[src], "set_paused", paused=False)["paused"]
            copy({"Text": text}, text=text)
    elif action == "clip_file":
        name = "测试-file.bin"
        data = bytes(range(256)) * 512 + bytes([src])
        (lab.homes[src] / name).write_bytes(data)
        rpc(lab.homes[src], "set_file_sharing", host_id=lab.ids[dst], enabled=True)
        rpc(
            lab.homes[dst],
            "set_incoming_file_sharing",
            host_id=lab.ids[src],
            enabled=True,
        )
        time.sleep(0.3)
        copy("File", files=1)
        saved = lab.homes[dst] / "Downloads" / "Rimless" / name
        assert saved.read_bytes() == data
        saved.unlink()
        rpc(lab.homes[src], "set_file_sharing", host_id=lab.ids[dst], enabled=False)
        rpc(
            lab.homes[dst],
            "set_incoming_file_sharing",
            host_id=lab.ids[src],
            enabled=False,
        )
    else:
        for i, mode in [
            (src, "receive-only"),
            (dst, "send-only"),
            (src, "off"),
            (src, "pause"),
        ]:
            lab.phase = "blocked_" + mode
            if mode == "pause":
                lab.pause(src, True)
            else:
                rpc(lab.homes[i], "set_safety", clipboard_mode=mode)
            time.sleep(0.3)
            text = f"blocked-{src}-{mode}"
            copy({"Text": text}, text=text, deliver=False)
            if mode == "pause":
                lab.pause(src, False)
            else:
                rpc(lab.homes[i], "set_safety", clipboard_mode="bidirectional")
            # A fresh user copy of identical content must sync after the policy change.
            lab.phase = "recopy_" + mode
            time.sleep(0.3)
            copy({"Text": text}, text=text)
    return {"action": action, "source": src, "elapsed": time.monotonic() - start}
