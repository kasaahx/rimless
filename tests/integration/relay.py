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
        self.delays = ()
        self.delayed = 0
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
                delays = self.delays
                if delays:
                    if self.closed.wait(delays[self.delayed % len(delays)]):
                        return
                    self.delayed += 1
                (b if src is a else a).sendall(data)
                self.forwarded += len(data)

    def close(self):
        self.closed.set()
        self.worker.join(timeout=3)


class DatagramRelay:
    """One socket per sender. Forward opaque datagrams to the opposite loopback peer."""

    def __init__(self):
        self.sockets = [
            socket.socket(socket.AF_INET, socket.SOCK_DGRAM) for _ in range(2)
        ]
        for sock in self.sockets:
            sock.bind(("127.0.0.1", 0))
        self.modes = ["pass", "pass"]
        self.dropped = [0, 0]
        self.forwarded = [0, 0]
        self.pending = [None, None]
        self.closed = threading.Event()
        self.worker = threading.Thread(target=self.run, daemon=True)
        self.worker.start()

    def port(self, i):
        return self.sockets[i].getsockname()[1]

    def run(self):
        peers = [None, None]
        while not self.closed.is_set():
            ready, _, _ = select.select(self.sockets, [], [], 0.05)
            for sock in ready:
                src = self.sockets.index(sock)
                dst = 1 - src
                data, peers[src] = sock.recvfrom(65535)
                mode = self.modes[src]
                if mode == "drop" or peers[dst] is None:
                    self.dropped[src] += 1
                    continue
                if mode == "swap" and self.pending[src] is None:
                    self.pending[src] = data
                    continue
                packets = [data]
                if self.pending[src] is not None:
                    packets.append(self.pending[src])
                    self.pending[src] = None
                for packet in packets:
                    self.sockets[dst].sendto(packet, peers[dst])
                    self.forwarded[src] += 1

    def close(self):
        self.closed.set()
        self.worker.join(timeout=2)
        for sock in self.sockets:
            sock.close()
