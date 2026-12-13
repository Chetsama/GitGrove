#!/usr/bin/env python3
"""Drive the actual TUI through a Linux PTY, no third-party test dependencies."""
import fcntl, os, pty, select, struct, subprocess, sys, tempfile, termios, time
from pathlib import Path

binary = Path(sys.argv[1] if len(sys.argv) > 1 else 'target/debug/gitgrove').resolve()
with tempfile.TemporaryDirectory() as tmp:
    def git(*args):
        return subprocess.check_output(['git', '-C', tmp, *args], stderr=subprocess.STDOUT).decode().strip()
    git('init', '-q', '-b', 'main'); git('config', 'user.name', 'Smoke'); git('config', 'user.email', 'smoke@example.invalid'); git('config', 'commit.gpgsign', 'false')
    file = Path(tmp) / 'src' / 'notes.txt'; file.parent.mkdir(); file.write_text('old text\n'); git('add', '.'); git('commit', '-qm', 'Initial commit'); git('branch', 'feature')
    file.write_text('new text\n'); git('commit', '-qam', 'Update notes')
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 32, 160, 0, 0))
    saved = termios.tcgetattr(slave)
    proc = subprocess.Popen([str(binary), '--graph', 'unicode', tmp], stdin=slave, stdout=slave, stderr=slave, env={**os.environ, 'TERM':'xterm-256color'})
    pending = b''
    def expect(text, timeout=10):
        global pending
        marker = b'\x1b[?2026l'
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            while marker in pending:
                frame, pending = pending.split(marker, 1)
                if text.encode() in frame: return frame
            if select.select([master], [], [], 0.1)[0]:
                try: pending += os.read(master, 65536)
                except OSError: break
            if proc.poll() is not None: break
        raise AssertionError(f'Expected {text!r}, got {pending[-3000:]!r}')
    def send(data, expected):
        os.write(master, data); return expect(expected)
    try:
        frame = expect('Update notes', timeout=15)
        assert b'MESSAGE / REFS' in frame and b'AUTHOR' in frame and b'DATE' in frame
        assert b'\x1b[38;5;' not in frame and b'\x1b[48;5;' not in frame
        assert b'\x1b[38;2;' not in frame and b'\x1b[48;2;' not in frame
        assert '◉'.encode() in frame and '●'.encode() in frame
        send(b'\x1b[C', 'CHANGED FILES')
        send(b'\x1b[A', 'CHANGED FILES')
        closed = send(b'\r', '▸ src/')
        assert b'notes.txt' not in closed
        send(b'\r', '▾ src/')
        send(b'\x1b[B', 'notes.txt')
        frame = send(b'\r', 'AFTER')
        assert b'old text' in frame and b'new text' in frame
        send(b'\x1b[C', 'CHANGED FILES')
        send(b'\x1b', 'HISTORY')
        send(b' ', 'BASE')
        send(b'\x1b[B', 'Initial commit')
        send(b'c', 'Parent:')
        # Click the first history row then Ctrl+click the second (SGR mouse).
        send(b'\x1b[<0;5;4M', 'Update notes')
        send(b'\x1b[<16;5;5M', 'BASE')
        send(b'c', 'Parent:')
        # Switch to feature, whose tip is the initial commit.
        file.write_text('dirty change\n')
        switched = send(b'\x1b\r', 'Stashed · switched to feature')
        assert b'GIT OUTPUT' not in switched
        assert b'2 commits' in switched
        assert git('branch', '--show-current') == 'feature'
        assert 'gitgrove:' in git('stash', 'list')
        assert not git('status', '--porcelain')
        send(b':output\r', 'GIT OUTPUT')
        send(b'\r', 'HISTORY')
        send(b':status\r', 'GIT OUTPUT')
        send(b'\r', 'HISTORY')
        # Checkout errors stay in the status bar, with full output available on demand.
        failure = send(b':switch missing\r', 'Switch failed')
        assert b'GIT OUTPUT' not in failure
        assert git('branch', '--show-current') == 'feature'
        send(b':output\r', 'GIT OUTPUT')
        send(b'\r', 'HISTORY')
        # Multiple local branches at the same commit must not be guessed.
        git('branch', 'alias')
        send(b'r', 'alias')
        ambiguous = send(b'\x1b\r', 'Multiple branches')
        assert b'GIT OUTPUT' not in ambiguous and b'SWITCH BRANCH' not in ambiguous
        assert git('branch', '--show-current') == 'feature'
        os.write(master, b'q'); proc.wait(timeout=10)
        assert proc.returncode == 0
        assert termios.tcgetattr(slave) == saved, 'terminal settings were not restored'
        print('TUI smoke test passed')
    finally:
        if proc.poll() is None: proc.kill(); proc.wait()
        os.close(master); os.close(slave)
