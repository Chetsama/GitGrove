#!/usr/bin/env python3
"""Exercise the real binary using a PTY that answers Kitty protocol queries.
No Kitty installation or graphics desktop is required for CI.
"""
import base64
import fcntl
import os
import pty
import re
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time
from pathlib import Path

BINARY = Path(sys.argv[1] if len(sys.argv) > 1 else 'target/debug/gitgrove').resolve()
ST = b'\x1b\\'
FRAME_END = b'\x1b[?2026l'
PACKET = re.compile(rb'\x1b_G([^;\x1b]*);([^\x1b]*)\x1b\\')


def check_image(frame, fmt, palette, cell=(12,24)):
    packets = [(dict(k.split(b'=', 1) for k in head.split(b',') if b'=' in k), body)
               for head, body in PACKET.findall(frame)]
    start = next(i for i, (k, _) in enumerate(packets) if k.get(b'a') == b'T')
    keys = packets[start][0]
    assert keys[b'f'] == str(fmt).encode() and keys[b'C'] == b'1'
    parts = []
    for k, b in packets[start:]:
        assert len(b) <= 4096 and len(b) % 4 == 0
        parts.append(b)
        if k[b'm'] == b'0':
            break
    else:
        raise AssertionError('Missing final graphics chunk')
    pixels = base64.b64decode(b''.join(parts), validate=True)
    w, h = int(keys[b's']), int(keys[b'v'])
    stride = 2 if fmt == 16 else 4
    assert w == int(keys[b'c']) * cell[0] and h == int(keys[b'r']) * cell[1]
    assert len(pixels) == w * h * stride
    assert 0 in pixels[stride-1::stride] and 255 in pixels[stride-1::stride]
    assert any(0 < a < 255 for a in pixels[stride-1::stride]), 'No antialiasing'
    if fmt == 16:
        assert set(pixels[::2]) <= {1, 2, 3, 4, 5, 6, 249}
        assert 249 in pixels[::2]
    else:
        assert any(pixels[i:i+3] in palette and pixels[i+3] == 255
                   for i in range(0, len(pixels), 4))
    assert b'\x1b[4;1H\x1b_Ga=T' in frame
    return pixels


def session(repo, kind):
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 32, 160, 0, 0))
    saved = termios.tcgetattr(slave)
    proc = subprocess.Popen([str(BINARY), '--graph', 'auto', str(repo)], stdin=slave,
                            stdout=slave, stderr=slave, env={**os.environ, 'TERM':'xterm-kitty'})
    pending = b''
    palette = [bytes([30*n, 60, 240-20*n]) for n in range(1, 7)]
    cell = (12,24)

    def read_until(marker, timeout=10):
        nonlocal pending
        end = time.monotonic() + timeout
        while marker not in pending and time.monotonic() < end:
            if select.select([master], [], [], .1)[0]:
                pending += os.read(master, 65536)
            if proc.poll() is not None:
                break
        assert marker in pending, (marker, pending[-2000:])
        data, pending = pending.split(marker, 1)
        return data + marker

    def reply():
        query = read_until(b'\x1b[c')
        ids = re.findall(rb'\x1b_Gi=(\d+),a=q,', query)
        assert len(ids) == 2
        data = b''
        if kind != 'fallback':
            data += b'\x1b_Gi=' + ids[0] + b';OK' + ST
            data += b'\x1b_Gi=' + ids[1] + (b';OK' if kind == 'indexed' else b';EINVAL:unsupported') + ST
        for n, rgb in enumerate(palette, 1):
            value = b'/'.join(f'{x:02x}'.encode() for x in rgb)
            data += b'\x1b]4;' + str(n).encode() + b';rgb:' + value + ST
        data += b'\x1b]10;rgb:ef/ee/ed' + ST + f'\x1b[6;{cell[1]};{cell[0]}t\x1b[?1;2c'.encode()
        os.write(master, data)

    def frame():
        return read_until(FRAME_END)

    def send(key):
        os.write(master, key)
        return frame()

    try:
        # Wait for splash to auto-dismiss, then the first main UI frame
        reply()
        first = frame()
        assert b'Merge feature' in first
        if kind == 'fallback':
            assert b'a=T,t=d' not in first and '◉'.encode() in first
        else:
            fmt = 16 if kind == 'indexed' else 32
            before = check_image(first, fmt, palette)
            # Keyboard selection changes the outlined node, not the row mapping.
            second = send(b'\x1b[B')
            assert b'Feature work' in second
            assert check_image(second, fmt, palette) != before
            # Opening a modal deletes the placement and uses text instead.
            modal = send(b'?')
            assert b'GIT OUTPUT' in modal and b'a=d,d=I' in modal and b'a=T,t=d' not in modal
            check_image(send(b'\r'), fmt, palette)
            # Refresh queries the theme again. A new RGB theme must alter pixels.
            palette[:] = [bytes([240-20*n, 170, 30*n]) for n in range(1, 7)]
            os.write(master, b'r'); reply(); refreshed = frame()
            after = check_image(refreshed, fmt, palette)
            if kind == 'rgba':
                assert after != before
            # Graph disappears when opening a file diff and returns on Escape.
            send(b'\x1b[C')
            diff = send(b'\r')
            assert b'AFTER' in diff and b'a=T,t=d' not in diff and b'a=d,d=I' in diff
            check_image(send(b'\x1b'), fmt, palette)
            # Checkout a dirty branch by double-clicking its commit row.
            # Stashing an untracked file creates a three-parent stash commit;
            # it must not leak into the history or disable the pixel renderer.
            def git(*args):
                return subprocess.check_output(['git', '-C', str(repo), *args], stderr=subprocess.STDOUT).decode().strip()
            (repo/'root.txt').write_text('dirty\n')
            (repo/'untracked.txt').write_text('untracked\n')
            (repo/'staged.txt').write_text('staged\n')
            git('add', 'staged.txt')
            # With compact layout (4 lanes), merge is row 4, feature tip row 6.
            # Click within the graph column (first 4 columns) at row 6.
            click = b'\x1b[<0;3;6M'  # column 3, row 6
            release = click[:-1] + b'm'
            os.write(master, click + release + click)
            check_image(frame(), fmt, palette)
            check_image(frame(), fmt, palette)  # Mouse release must not cancel double-click.
            switched = frame()
            assert b'GIT OUTPUT' not in switched and b'SWITCH BRANCH' not in switched
            assert 'Stashed · switched to feature'.encode() in switched
            assert b'4 commits' in switched
            check_image(switched, fmt, palette)
            assert git('branch', '--show-current') == 'feature'
            assert not git('status', '--porcelain')
            assert len(git('rev-list', '--parents', '-n', '1', 'refs/stash').split()) == 4
            assert 'gitgrove:' in git('stash', 'list')
            # A clean double-click back to main also leaves graphics active.
            click = b'\x1b[<0;5;4M'
            release = click[:-1] + b'm'
            os.write(master, click + release + click)
            check_image(frame(), fmt, palette)
            check_image(frame(), fmt, palette)  # Mouse release must not cancel double-click.
            switched = frame()
            assert b'Switched to main' in switched and b'GIT OUTPUT' not in switched
            check_image(switched, fmt, palette)
            assert git('branch', '--show-current') == 'main'
            assert len(git('stash', 'list').splitlines()) == 1
            # Explicit output is still available, without a forced popup.
            os.write(master, b':output\r')
            output = read_until(b'GIT OUTPUT') + frame()
            assert b'GIT OUTPUT' in output
            check_image(send(b'\r'), fmt, palette)
            # A font/window resize triggers a fresh cell-size query.
            cell = (14,28)
            fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 30, 150, 0, 0))
            reply(); check_image(frame(), fmt, palette, cell)
        os.write(master, b'q')
        end = read_until(b'\x1b[?1049l')
        if kind != 'fallback':
            assert b'a=d,d=I' in end
        proc.wait(timeout=10)
        assert proc.returncode == 0 and termios.tcgetattr(slave) == saved
    finally:
        if proc.poll() is None:
            proc.kill(); proc.wait()
        os.close(master); os.close(slave)
    print(f'Kitty {kind} smoke test passed')


with tempfile.TemporaryDirectory() as tmp:
    def git(*args):
        subprocess.run(['git', '-C', str(repo), *args], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    for kind in ('indexed', 'rgba', 'fallback'):
        repo = Path(tmp)/kind
        repo.mkdir()
        git('init', '-b', 'main'); git('config', 'user.name', 'Smoke'); git('config', 'user.email', 'smoke@example.invalid'); git('config', 'commit.gpgsign', 'false')
        (repo/'root.txt').write_text('root\n'); git('add', '.'); git('commit', '-m', 'Root'); git('branch', 'feature')
        (repo/'main.txt').write_text('main\n'); git('add', '.'); git('commit', '-m', 'Main work')
        git('switch', 'feature'); (repo/'feature.txt').write_text('feature\n'); git('add', '.'); git('commit', '-m', 'Feature work')
        git('switch', 'main'); git('merge', '--no-ff', 'feature', '-m', 'Merge feature')
        session(repo, kind)
