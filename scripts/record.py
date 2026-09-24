#!/usr/bin/env python3
"""Record what a real program sends, on a machine with no Rust toolchain.

The recorder that matters is `crates/wf-daemon/examples/record.rs` (L1 M1.6):
it is the daemon's own path, so what it captures is what a session would have
seen. This is the same tool for the one machine that cannot run it — the Ubuntu
beside this Windows, which has no cargo and is not worth installing one on to
take four recordings.

Same options, same output: raw bytes, exactly as they arrived, into --out.

    python3 scripts/record.py --out fixtures/vim.100x28.log \\
        --cols 100 --rows 28 --for 6000 \\
        --send 800:'ihello\\e' --send 2000:':q!\\r' -- vim

The one thing it does not do is answer the child's questions. Nothing on unix
blocks waiting for a cursor report the way a pseudoconsole does, so a recording
made here is the child talking to a terminal that never talks back — which is
worth knowing when reading a fixture that contains an unanswered query.
"""

import argparse
import errno
import os
import pty
import select
import signal
import sys
import termios
import time


def unescape(text):
    """`\\r`, `\\n`, `\\t`, `\\e` and `\\\\`, as the Rust recorder reads them."""
    out = bytearray()
    i = 0
    while i < len(text):
        c = text[i]
        if c != "\\":
            out.extend(c.encode())
            i += 1
            continue
        i += 1
        if i >= len(text):
            out.extend(b"\\")
            break
        nxt = text[i]
        out.extend(
            {"r": b"\r", "n": b"\n", "t": b"\t", "e": b"\x1b", "\\": b"\\"}.get(
                nxt, ("\\" + nxt).encode()
            )
        )
        i += 1
    return bytes(out)


def timed(value, what):
    ms, _, rest = value.partition(":")
    if not rest and ":" not in value:
        raise argparse.ArgumentTypeError(f"{what} wants MS:...")
    return int(ms) / 1000.0, rest


def main():
    ap = argparse.ArgumentParser(add_help=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--cols", type=int, default=120)
    ap.add_argument("--rows", type=int, default=30)
    ap.add_argument("--for", dest="run_for", type=int, default=6000)
    ap.add_argument("--send", action="append", default=[])
    ap.add_argument("--resize", action="append", default=[])
    ap.add_argument("rest", nargs=argparse.REMAINDER)
    args = ap.parse_args()

    argv = [a for a in args.rest if a != "--"]
    if not argv:
        ap.error("no program to run")

    sends = sorted(
        (at, unescape(text)) for at, text in (timed(s, "--send") for s in args.send)
    )
    resizes = []
    for value in args.resize:
        at, size = timed(value, "--resize")
        cols, _, rows = size.partition("x")
        resizes.append((at, int(cols), int(rows)))
    resizes.sort()

    pid, fd = pty.fork()
    if pid == 0:
        os.environ["TERM"] = "xterm-256color"
        os.execvp(argv[0], argv)
        os._exit(127)

    # The terminal is left exactly as the child was given it — echo on, line
    # discipline on — because that is the terminal a session gets, and a
    # fixture recorded through a quieter one is a fixture of something else.
    set_size(fd, args.cols, args.rows)

    log = bytearray()
    started = time.monotonic()
    run_for = args.run_for / 1000.0
    next_send = next_resize = 0
    while time.monotonic() - started < run_for:
        now = time.monotonic() - started
        while next_send < len(sends) and sends[next_send][0] <= now:
            os.write(fd, sends[next_send][1])
            next_send += 1
        while next_resize < len(resizes) and resizes[next_resize][0] <= now:
            _, cols, rows = resizes[next_resize]
            set_size(fd, cols, rows)
            next_resize += 1
        ready, _, _ = select.select([fd], [], [], 0.02)
        if not ready:
            if os.waitpid(pid, os.WNOHANG)[0] == pid:
                break
            continue
        try:
            chunk = os.read(fd, 65536)
        except OSError as e:
            if e.errno in (errno.EIO, errno.EBADF):
                break
            raise
        if not chunk:
            break
        log.extend(chunk)

    try:
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
    except OSError:
        pass
    os.close(fd)

    out = os.path.abspath(args.out)
    os.makedirs(os.path.dirname(out), exist_ok=True)
    with open(out, "wb") as f:
        f.write(log)
    print(f"record: {len(log)} bytes from {argv[0]} into {out}", file=sys.stderr)


def set_size(fd, cols, rows):
    import fcntl
    import struct

    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))


if __name__ == "__main__":
    main()
