"""Single-session loopback TCP relay. UDP is explicitly outside this probe."""

import select
import socket
import threading


class Relay:
    def __init__(self, target):
        self.target = target
        self.listener = socket.socket()
        self.listener.bind(("127.0.0.1", 0))
        self.listener.listen()
        self.listener.settimeout(0.2)
        self.address = f"127.0.0.1:{self.listener.getsockname()[1]}"
        self.forwarded = 0
        self.blocked = frozenset()
        self.closed = threading.Event()
        self.worker = threading.Thread(target=self.run, daemon=True)
        self.worker.start()

    def run(self):
        with self.listener:
            while not self.closed.is_set():
                try:
                    incoming, _ = self.listener.accept()
                    with (
                        incoming,
                        socket.create_connection(self.target, timeout=1) as outgoing,
                    ):
                        incoming.settimeout(1)
                        self.transfer(incoming, outgoing)
                except OSError:
                    continue  # The receiver may be restarting.

    def transfer(self, a, b):
        while not self.closed.is_set():
            streams = [s for i, s in enumerate((a, b)) if i not in self.blocked]
            if not streams:
                self.closed.wait(0.05)
                continue
            ready, _, _ = select.select(streams, [], [], 0.05)
            for src in ready:
                data = src.recv(65536)
                if not data:
                    return
                (b if src is a else a).sendall(data)
                self.forwarded += len(data)

    def close(self):
        self.closed.set()
        self.worker.join(timeout=3)
