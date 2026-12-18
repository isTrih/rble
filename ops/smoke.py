#!/usr/bin/env python3
"""Exercise an isolated Rble instance through the public wire protocol on loopback."""

from contextlib import contextmanager
from pathlib import Path
import secrets
import signal
import socket
import ssl
import sqlite3
import struct
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
SERVER = ROOT / "build/rble-server"
HOST = "127.0.0.1"
VERSION = 1 << 48 | 5 << 32 | 939 << 16


def exact(stream, count):
    data = bytearray()
    while len(data) < count:
        chunk = stream.recv(count - len(data))
        if not chunk:
            raise EOFError("Disconnected before completing a frame")
        data.extend(chunk)
    return bytes(data)


def send(stream, kind, message):
    payload = message if isinstance(message, bytes) else message.SerializeToString()
    stream.sendall(struct.pack("!HI", kind, len(payload)) + payload)


def receive(stream, expected):
    for _ in range(64):
        kind, length = struct.unpack("!HI", exact(stream, 6))
        assert length <= 8 * 1024 * 1024
        body = exact(stream, length)
        if kind == expected:
            return body
        if kind == 4 or (expected == 4 and kind == 5):
            raise AssertionError(f"Unexpected login result {kind}")
    raise AssertionError(f"No frame of type {expected}")


@contextmanager
def instance(args, port, host=HOST):
    process = subprocess.Popen([*args, "-fg"])
    try:
        ipv6 = host == "::1"
        with socket.socket(socket.AF_INET6 if ipv6 else socket.AF_INET, socket.SOCK_DGRAM) as udp:
            udp.connect((host, port))
            if sys.platform == "linux":
                level, request, field = ((socket.IPPROTO_IPV6, socket.IPV6_RECVTCLASS, socket.IPV6_TCLASS)
                                         if ipv6 else (socket.IPPROTO_IP, socket.IP_RECVTOS, socket.IP_TOS))
                udp.setsockopt(level, request, 1)
            udp.settimeout(0.4)
            stamp = secrets.token_bytes(8)
            for _ in range(60):
                if process.poll() is not None:
                    raise RuntimeError(f"Server exited with {process.returncode}")
                try:
                    udp.send(bytes(4) + stamp)
                    if sys.platform == "linux":
                        # Observe the actual packet from the voice socket without raw socket privileges.
                        data, headers, _, _ = udp.recvmsg(1024, socket.CMSG_SPACE(4))
                        assert any(layer == level and kind == field and int.from_bytes(value, sys.byteorder) == 46 << 2
                                   for layer, kind, value in headers), "Voice UDP lacks expedited forwarding"
                    else:
                        data = udp.recv(1024)
                    assert len(data) == 24 and data[4:12] == stamp
                    assert struct.unpack_from("!I", data, 16)[0] == 100
                    break
                except (ConnectionRefusedError, TimeoutError):
                    time.sleep(0.1)
            else:
                raise TimeoutError("No extended UDP status reply")
        yield process
    finally:
        process.terminate()
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
            raise


def test(directory):
    subprocess.run(["protoc", "-I", str(ROOT / "src"), "--python_out", str(directory),
                    "Mumble.proto", "MumbleUDP.proto"], check=True)
    sys.path.insert(0, str(directory))
    import Mumble_pb2 as control
    import MumbleUDP_pb2 as media

    with socket.socket() as reserve:
        reserve.bind((HOST, 0))
        port = reserve.getsockname()[1]
    config = directory / "server.ini"
    database = directory / "rble.sqlite"
    guest = secrets.token_hex(16)
    admin = secrets.token_hex(24)
    sample = (ROOT / "ops/rble.ini").read_text()
    sample = sample.replace("port=64738", f"port={port}")
    sample = sample.replace("/var/lib/rble/rble.sqlite", str(database))
    config.write_text(sample + f"\nserverpassword={guest}\n")
    args = [SERVER, "-ini", config]

    # Only this private test instance uses a freshly generated, self-signed
    # certificate. Pin its DER on the first connection and after every restart.
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    tls.check_hostname = False
    tls.verify_mode = ssl.CERT_NONE
    certificate = None

    @contextmanager
    def login(name, password, reject=None, *, room="Rble", welcome="Welcome to Rble"):
        nonlocal certificate
        with socket.create_connection((HOST, port), timeout=5) as tcp:
            with tls.wrap_socket(tcp, server_hostname="localhost") as stream:
                cert = stream.getpeercert(binary_form=True)
                assert cert and (certificate is None or cert == certificate)
                certificate = cert
                version = control.Version.FromString(receive(stream, 0))
                assert version.version_v2 == VERSION
                send(stream, 0, control.Version(version_v2=VERSION, release="Rble CI"))
                send(stream, 2, control.Authenticate(username=name, password=password, opus=True))
                if reject is not None:
                    assert control.Reject.FromString(receive(stream, 4)).type == reject
                    yield
                    return
                setup = control.CryptSetup.FromString(receive(stream, 15))
                assert len(setup.key) == len(setup.client_nonce) == len(setup.server_nonce) == 16
                root = control.ChannelState.FromString(receive(stream, 7))
                assert root.channel_id == 0 and root.name == room
                sync = control.ServerSync.FromString(receive(stream, 5))
                assert sync.session and sync.max_bandwidth == 558000
                assert sync.welcome_text == welcome
                send(stream, 3, control.Ping(timestamp=1234))
                assert control.Ping.FromString(receive(stream, 3)).timestamp == 1234
                yield stream, sync.session

    with instance(args, port) as process:
        with login("Guest", "", control.Reject.WrongServerPW):
            pass
        with login("SuperUser", "", control.Reject.WrongUserPW):
            pass
        with login("Speaker", guest) as (speaker, session), login("Listener", guest) as (listener, _):
            # One silent Opus frame over TLS. The server should annotate the sender.
            frame = media.Audio(target=0, frame_number=42, opus_data=b"\xf8\xff\xfe")
            send(speaker, 1, b"\x00" + frame.SerializeToString())
            packet = receive(listener, 1)
            assert packet[0] == 0
            relayed = media.Audio.FromString(packet[1:])
            assert relayed.sender_session == session and relayed.frame_number == 42
            assert relayed.opus_data == frame.opus_data
            original = config.read_text()
            rotated = secrets.token_hex(16)
            changed = original.replace(guest, rotated).replace("registerName=Rble", "registerName=Studio")
            changed = changed.replace("Welcome to Rble", "声场 Studio")
            config.write_text(changed)
            process.send_signal(signal.SIGHUP)
            assert control.ChannelState.FromString(receive(listener, 7)).name == "Studio"
            with login("OldKey", guest, control.Reject.WrongServerPW):
                pass
            with login("NewKey", rotated, room="Studio", welcome="声场 Studio"):
                pass
            # An invalid batch must not change the room or disable the password.
            config.write_text(original.replace("timeout=30", "timeout=-1"))
            process.send_signal(signal.SIGHUP)
            time.sleep(0.15)
            with login("AfterInvalid", rotated, room="Studio", welcome="声场 Studio"):
                pass
            config.write_text(original)
            process.send_signal(signal.SIGHUP)
            assert control.ChannelState.FromString(receive(listener, 7)).name == "Rble"
            send(speaker, 1, b"\x00" + frame.SerializeToString())
            assert media.Audio.FromString(receive(listener, 1)[1:]).sender_session == session
            print("PASS hot reload, password rotation, rejected invalid batch and uninterrupted audio")
    print("PASS UDP status, TLS, guest password, disabled SuperUser, state sync, ping, two-session Opus relay")

    subprocess.run([*args, "-readsupw"], input=(admin + "\n").encode(), check=True)
    with instance(args, port), login("SuperUser", admin):
        pass
    subprocess.run([*args, "-disablesu"], check=True)
    with instance(args, port), login("SuperUser", admin, control.Reject.WrongUserPW):
        pass
    if sys.platform == "linux" and socket.has_ipv6:
        try:
            with socket.socket(socket.AF_INET6) as reserve:
                reserve.bind(("::1", 0))
                port6 = reserve.getsockname()[1]
        except OSError:
            print("SKIP IPv6 loopback unavailable")
        else:
            config.write_text(sample.replace(f"host={HOST}", "host=::1").replace(f"port={port}", f"port={port6}")
                              + f"\nserverpassword={guest}\n")
            with instance(args, port6, "::1"):
                print("PASS UDP traffic class on IPv4 and IPv6 loopback")
    with sqlite3.connect(database) as db:
        assert db.execute("PRAGMA integrity_check").fetchone() == ("ok",)
    print("PASS local password reset, disable, TLS identity persistence and SQLite integrity")


if __name__ == "__main__":
    if not __debug__:
        sys.exit("Run without python -O to keep all checks enabled.")
    with tempfile.TemporaryDirectory(prefix="rble-smoke-") as temp:
        test(Path(temp))
