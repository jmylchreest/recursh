"""Exercise only synthetic history in a disposable login and kernel keyring."""
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time


def navigation(root, cli, send, expect):
    """Drive the real widget across viewport boundaries with a full result set."""
    path = Path(root) / "navigation.ndjson"
    with path.open("w") as out:
        for i in range(10000):
            stamp = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(1700000000 - i))
            print(json.dumps(dict(id=str(i), command=f"echo bench-{i:05}",
                                  cwd=f"/row-{i:05}", hostname="test-host",
                                  timestamp=stamp, duration_ns=1000, exit=0)), file=out)
    assert b"Imported 10000" in cli("import", "atuin", path)
    send("bench-\x12\t")
    expect("/row-00000")
    down, up = "\x1b[B", "\x1b[A"
    timings = []
    for i in range(1, 41):
        start = time.monotonic()
        send(up)
        expect(f"/row-{i:05}")
        timings.append(1000 * (time.monotonic() - start))
    timings.sort()
    print(f"10k matches: p50 {timings[19]:.2f} ms, p95 {timings[37]:.2f} ms")
    for keys, end in [(up * 80, 120), (down * 80, 40)]:
        start = time.monotonic()
        send(keys)
        output = expect(f"/row-{end:05}")
        print(f"80 arrows: {(time.monotonic()-start)*1000:.2f} ms, {len(output)} bytes")
    start = time.monotonic()
    for step in range(60):
        time.sleep(max(0, start + step / 60 - time.monotonic()))
        send(up if step < 30 else down)
        expect(f"/row-{41 + step if step < 30 else 99 - step:05}")
    print(f"60 paced arrows with reversal: {(time.monotonic()-start)*1000:.2f} ms")
    send("\x12")
    expect("/row-00041")
    send("\x13")
    expect("/row-00040")
    send(down * 70 + up * 7 + "\r")
    expect("READY> echo bench-00007")
    send("\x03")
    expect("READY> ")


def exercise(root):
    binary = Path(sys.argv[1]).resolve()
    env = dict(HOME=root, XDG_STATE_HOME=root, TERM="xterm",
               PATH=f"{binary.parent}:/usr/bin:/bin", PS1="READY> ")
    pid, fd = pty.fork()
    if pid == 0:
        os.execvpe("zsh", ["zsh", "-dfi"], env)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 100, 0, 0))

    def send(text):
        os.write(fd, text.encode())

    seen = b""

    def expect(marker):
        nonlocal seen
        until = time.monotonic() + 20
        while marker.encode() not in seen:
            if time.monotonic() >= until:
                raise AssertionError((marker, seen[-800:]))
            if select.select([fd], [], [], 0.2)[0]:
                seen += os.read(fd, 8192)
        before, _, seen = seen.partition(marker.encode())
        return before

    def command(text):
        send(text + "\r")
        return expect("READY> ")

    def cli(*args):
        return subprocess.check_output([binary, *args], env=env, stdin=subprocess.DEVNULL)

    try:
        expect("READY> ")
        assert json.loads(cli("status","--verbose","--json"))["paths"]["state"] == f"{root}/recursh"
        assert not (Path(root) / "recursh").exists()
        send("recursh unlock --passphrase\r")
        for prompt in ("New Recursh passphrase:", "Confirm passphrase:"):
            expect(prompt)
            send("synthetic testing only\r")
        result = expect("READY> ")
        assert b"unlocked" in cli("status"), result
        command('eval "$(recursh init zsh)"')
        if "--navigation" in sys.argv:
            navigation(root, cli, send, expect)
            return
        command("echo synthetic-needle")
        command("false")
        assert b"status=1" in command('echo status=$?')
        command(" echo omitted")
        command("echo password=synthetic-canary")
        command("RECURSH_PRIVATE=1")
        command("echo private-canary")
        command("unset RECURSH_PRIVATE")
        command("echo 'lineone\rlinetwo'")
        command("cd /")
        events = [json.loads(row) for row in cli("history", "--json").splitlines()]
        by_command = {row["command"]: row for row in events}
        assert by_command["false"]["exit"] == 1, events
        assert by_command["cd /"]["logical"] == os.getcwd()
        assert abs(by_command["cd /"]["start_us"] / 1e6 - time.time()) < 30
        assert "echo 'lineone\nlinetwo'" in by_command, events
        assert not any("omitted" in s or "canary" in s for s in by_command)
        assert len(cli("search", "--success", "needle echo").splitlines()) == 1
        assert b"synthetic-needle" in cli("stats", "top")
        send("\x12")
        expect("):")
        send("needle\t")
        expect("\x1b[?1049h")
        expect("global distinct")
        send("\x04")
        expect("global all")
        send("\t")
        expect("\x1b[?1049l")
        expect("): needle")
        send("\r")
        expect("READY> echo synthetic-needle")
        send("\x03")
        expect("READY> ")
        assert cli("history", "--json").count(b"synthetic-needle") == 1
        send("\x12")
        expect("):")
        send("\x1b")
        expect("READY> ")
        send("\x12")
        expect("):")
        send("lineone\x1b[C")
        expect("Multiline command")
        send("\x1b[C")
        expect("Multiline command")
        send("\x1b")
        expect("READY> ")
        # Right hands the selection to ZLE. Edits land at the end without running it.
        send("needle\x12\t")
        expect("Tab compact")
        send("\x1b[C")
        expect("READY> echo synthetic-needle")
        send("-edited")
        expect("-edited")
        send("\x03")
        expect("READY> ")
        assert cli("history", "--json").count(b"synthetic-needle") == 1
        # While ZLE waits for a selection, another shell submits new executions.
        def capture(text):
            stamp = str(time.time_ns() // 1000)
            fields = [text, "/other", "/other", "other", "peer", "5.9",
                      "/bin/zsh", stamp, stamp, "0"]
            subprocess.run([binary, "__hook", "capture"], env=env,
                           input="\0".join(fields).encode(), check=True)

        send("freshmarker\x12")
        expect("No matching commands")
        expect("(recursh): freshmarker")
        capture("echo freshmarker-one")
        expect("echo freshmarker-one")
        capture("echo freshmarker-two")
        expect("echo freshmarker-one")
        send("\t")
        expect("echo freshmarker-two")
        expect("echo freshmarker-one")
        send("\r")
        expect("READY> echo freshmarker-one")
        send("\x03")
        expect("READY> ")
        # Scope selection preserves the query and never inserts the scope into ZLE.
        send("freshmarker\x12")
        expect("[global] (other): freshmarker")
        send("\x0f")
        expect("Scope > ")
        expect("@other")
        send("OTHe\r")
        expect("@other: freshmarker")
        send("\x15synthetic-needle")
        expect("@other: synthetic-needle")
        send("\t")
        expect("No matching commands")
        send("\t\x15freshmarker")
        expect("@other: freshmarker")
        send("\x0fno-such-host")
        expect("No matching scopes")
        send("\x1b")
        expect("@other: freshmarker")
        send("\x0flocal\r")
        expect("[local] (other): freshmarker")
        send("\x0fglobal\r")
        expect("[global] (other): freshmarker")
        send("\r")
        expect("READY> echo freshmarker-two")
        send("\x03")
        expect("READY> ")
        assert b"bindkey " not in cli("init", "zsh", "--no-bind")
        assert cli("history", "--json") == cli("search", "--all", "--json")
        config = Path(root) / ".config/recursh/config.toml"
        config.parent.mkdir(parents=True, exist_ok=True)
        config.write_text('[ui]\nstyle="inline"\nposition="below"\nprompt="find> "\ncontext="host-age"\n')
        send("freshmarker\x12")
        expect("[global] find> freshmarker")
        expect("echo freshmarker-two")
        expect("other")
        send("\t\x1b[B")
        expect("> echo freshmarker-one")
        send("\x07")
        expect("READY> freshmarker")
        send("\x03")
        expect("READY> ")
        config.write_text('[search]\nscope="local"\n[ui]\nstyle="expanded"\n')
        send("\x12")
        expect("\x1b[?1049h")
        expect("local distinct")
        send("\x1b")
        expect("READY> ")
        assert b"false" in cli("search", "--failed", "--since", "1h", "exit:1 false")
        assert b"freshmarker-one" in cli("search", "@other freshmarker !two")
        assert b"freshmarker-two" not in cli("search", "@other freshmarker !two")
        assert b"freshmarker-one" in cli("search", "cwd:/other", "--duration", "<1s")
        for source, data in {
            "zsh": ": 1700000000:2;echo imported-zsh",
            "bash": "#1700000001\necho imported-bash",
            "fish": "- cmd: echo imported-fish\n  when: 1700000002",
            "atuin": json.dumps(dict(id="test", command="echo imported-atuin",
                    exit=0, timestamp="2023-11-14T22:13:23Z", duration_ns=1000))
        }.items():
            path = Path(root) / ("export-" + source)
            path.write_text(data)
            assert b"Would import 1" in cli("import", source, path, "--dry-run")
            assert b"Imported 1" in cli("import", source, path)
            assert b"1 duplicates" in cli("import", source, path)
        assert len(cli("search", "imported-").splitlines()) == 4
        demo = Path(root) / "demo.ndjson"
        demo.write_bytes(cli("recap", "--demo", "--export"))
        assert b"Would import 15295" in cli("import", "atuin", demo, "--dry-run")
        assert not cli("search", "@atlas")
        exported = [json.loads(line) for line in cli("recap", "--local", "--year", "2023", "--export").splitlines()]
        assert len(exported) == 4, exported
        assert {e["command"] for e in exported} == {"echo imported-" + shell for shell in ("zsh", "bash", "fish", "atuin")}
        assert b"4 commands" in cli("recap", "--year", "2023", "--plain")
        html = cli("recap", "--year", "2023", "--html")
        assert b"2023" in html[:300] and b"4 commands" in html and b"echo imported-" in html
        assert b"DEMO" not in html[:1500]
        assert cli("recap", "--year", "1900", "--export") == b""
        assert b"\x1b[48;2;" not in command("recursh recap --demo")
        config.write_text('[ui]\nstyle="expanded"\ntheme="aurora"\n')
        command("export COLORTERM=truecolor")
        send("\x12")
        expect("\x1b[48;2;")
        send("needle\t")
        expect("\x1b[?1049l")
        expect("\x1b[48;2;")
        send("\r")
        expect("READY> echo synthetic-needle")
        send("\x03")
        expect("READY> ")
        command("export NO_COLOR=1")
        send("\x12")
        assert b"\x1b[48;2;" not in expect("Tab compact")
        send("\x1b")
        expect("READY> ")
        command("unset NO_COLOR")
        send("recursh recap --demo\r")
        expect("THE YEAR")
        send(" ")
        expect("Space play")
        send("\x1b[C")
        expect("ON REPEAT")
        send("q")
        expect("\x1b[?1049l")
        expect("READY> ")
        command("recursh lock")
        assert b"locked" in cli("status") and b"unlocked" not in cli("status")
        command("echo while-locked")
        send("recursh unlock\r")
        expect("Passphrase:")
        send("synthetic testing only\r")
        expect("READY> ")
        assert b"while-locked" not in cli("history", "--json")
        print("Zsh capture, search, status, Ctrl-R and lock passed")
    finally:
        subprocess.run([binary, "lock"], env=env, check=False)
        os.close(fd)
        os.waitpid(pid, 0)


with tempfile.TemporaryDirectory() as home:
    exercise(home)
