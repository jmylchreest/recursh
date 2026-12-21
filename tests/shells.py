"""Synthetic Bash and Fish integration. Run inside the disposable test bus."""
import json
import os
import pty
import select
import sys
import time
import subprocess
from pathlib import Path

binary = Path(sys.argv[1]).resolve()
for shell, argv, setup in [
    ("bash", ["bash", "--norc", "-i"], 'eval "$(recursh init bash)"'),
    ("fish", ["fish", "--no-config", "-i"], "recursh init fish | source"),
]:
    env = dict(os.environ, PATH=f"{binary.parent}:/usr/bin:/bin",
               TERM="dumb" if shell == "fish" else "xterm", PS1="READY> ", XDG_STATE_HOME=f"{os.environ['HOME']}/{shell}")
    pid, fd = pty.fork()
    if pid == 0:
        os.execvpe(shell, argv, env)
    try:
        buf = b""
        def command(text, marker=b"READY> "):
            global buf
            if text is not None:
                os.write(fd, (text + "\r").encode())
            end = time.monotonic() + 10
            while marker not in buf:
                if time.monotonic() > end:
                    raise AssertionError((shell, buf[-500:]))
                if select.select([fd], [], [], 0.2)[0]:
                    chunk = os.read(fd, 8192)
                    if b"\x1b[0c" in chunk:
                        os.write(fd,b"\x1b[?1;2c")
                    buf += chunk
            _, _, buf = buf.partition(marker)

        if shell == "fish":
            command("function fish_prompt; printf 'READY%s ' '>' >/dev/tty; end")
        else:
            command(None)
            command("echo before")
        if shell == "fish":
            # This epoch can yield fractional microseconds in Fish math.
            command("function date; echo 1797810700; end")
        command(setup)
        # Fish can repaint the prompt without executing a command. Wait for a
        # marker that only the running shell can produce, never the PTY echo.
        command("printf 'HOOK-%s:%s\\n' READY $RECURSH_SKIPPED", b"HOOK-READY:0")
        command(None)
        command("echo synthetic-shell")
        command("echo synthe\x1br",b"synthetic-shell")
        command(None)
        command("false")
        command("echo after")
        command("echo password=synthetic")
        command("printf 'CAPTURE-%s:%s\\n' DONE $RECURSH_SKIPPED", b"CAPTURE-DONE:")
        # The marker is emitted before the prompt hook finishes its keyring read.
        command(None)
        rows = subprocess.check_output([binary, "history", "--json"], env=env)
        history = {r["command"]: r for r in map(json.loads, rows.splitlines())}
        assert "echo synthe" not in history, history
        assert "echo synthetic-shell" in history, history
        assert history["echo synthetic-shell"]["shell"] == shell
        if shell == "fish":
            captured = history["echo synthetic-shell"]
            assert captured["start_us"] + captured["duration_us"] == 1797810700000000
            assert captured["duration_us"] % 1000 == 0
        assert history["false"]["exit"] == 1, history
        assert "echo password=synthetic" not in history
        print(shell, "capture passed")
    finally:
        os.close(fd)
        os.waitpid(pid, 0)
