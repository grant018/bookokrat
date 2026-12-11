#!/usr/bin/env python3
"""Stands between the readers under test and the Wayland compositor, and
hides the primary selection from them.

A web view that selects text takes the desktop's primary selection (what
the middle mouse button pastes), and drops its own selection when another
program takes it back. Readers under test would overwrite the selection
of the person at the machine, and lose theirs to that person and to one
another. So they connect here instead: everything is passed on both ways
as it comes, except the compositor's announcement of the primary
selection, which they never hear.

    display.py <socket to listen on>

Prints "ready" once it listens. Ends when its input closes.
"""

import array
import os
import socket
import struct
import sys
import threading

HIDDEN = (b"zwp_primary_selection_device_manager_v1", b"gtk_primary_selection_device_manager")
FDS = socket.CMSG_LEN(64 * array.array("i").itemsize)


def receive(conn):
    data, ancillary, _, _ = conn.recvmsg(65536, FDS)
    fds = array.array("i")
    for level, kind, payload in ancillary:
        if level == socket.SOL_SOCKET and kind == socket.SCM_RIGHTS:
            fds.frombytes(payload[: len(payload) - (len(payload) % fds.itemsize)])
    return data, list(fds)


def send(conn, data, fds):
    ancillary = [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", fds))] if fds else []
    sent = conn.sendmsg([data], ancillary)
    for fd in fds:
        os.close(fd)
    if sent < len(data):
        conn.sendall(data[sent:])


def messages(buffer):
    """Splits whole messages off the front of `buffer`: (object, opcode, bytes)."""
    out = []
    while len(buffer) >= 8:
        target, word = struct.unpack_from("=II", buffer)
        size = word >> 16
        if size < 8 or len(buffer) < size:
            break
        out.append((target, word & 0xFFFF, bytes(buffer[:size])))
        del buffer[:size]
    return out


def pump(source, sink, registries, from_client):
    buffer = bytearray()
    # File descriptors travel with bytes: they wait for some to go with.
    fds = []
    try:
        while True:
            data, more = receive(source)
            if not data:
                break
            buffer += data
            fds += more
            passed = bytearray()
            for target, opcode, message in messages(buffer):
                if from_client:
                    # wl_display.get_registry names the object globals are announced on.
                    if target == 1 and opcode == 1:
                        registries.add(struct.unpack_from("=I", message, 8)[0])
                elif target in registries and opcode == 0:
                    length = struct.unpack_from("=I", message, 12)[0]
                    if message[16 : 16 + length].rstrip(b"\0") in HIDDEN:
                        continue
                passed += message
            if passed:
                send(sink, bytes(passed), fds)
                fds = []
    except OSError:
        pass
    finally:
        for end in (source, sink):
            try:
                end.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass


def serve(client, upstream):
    server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    try:
        server.connect(upstream)
    except OSError as e:
        print(f"Failed to reach the compositor at {upstream}: {e}", file=sys.stderr)
        client.close()
        return
    registries = set()
    threading.Thread(target=pump, args=(client, server, registries, True), daemon=True).start()
    threading.Thread(target=pump, args=(server, client, registries, False), daemon=True).start()


def main():
    path = sys.argv[1]
    display = os.environ.get("WAYLAND_DISPLAY", "wayland-0")
    upstream = display if os.path.isabs(display) else os.path.join(os.environ["XDG_RUNTIME_DIR"], display)
    listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    listener.bind(path)
    listener.listen(64)
    threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
    print("ready", flush=True)
    while True:
        client, _ = listener.accept()
        serve(client, upstream)


if __name__ == "__main__":
    main()
