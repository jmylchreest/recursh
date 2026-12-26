"""Exercise only synthetic history in a disposable login and kernel keyring."""
import base64
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import socket
import struct
import subprocess
import sys
import tempfile
import termios
import time
import shlex


def navigation(root, cli, send, expect):
    """Drive the real widget across viewport boundaries with a full result set."""
    size = 100000 if "--large" in sys.argv else 10000
    path = Path(root) / "navigation.ndjson"
    with path.open("w") as out:
        for i in range(size):
            stamp = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(1700000000 - i))
            print(json.dumps(dict(id=str(i), command=f"echo bench-{i:05}",
                                  cwd=f"/row-{i:05}", hostname="test-host",
                                  timestamp=stamp, duration_ns=1000, exit=0)), file=out)
        print(json.dumps(dict(id="old", command="ben", cwd="/old", hostname="test-host",
                              timestamp="2001-01-01T00:00:00Z", duration_ns=1000, exit=0)), file=out)
    assert f"Imported {size + 1}".encode() in cli("import", "atuin", path)
    best = cli("search", "--mode", "fuzzy", "--json", "--limit", "1", "ben")
    assert json.loads(best)["command"] == "ben"
    send("bench-\x12")
    expect("/row-00000")
    edits = []
    for _ in range(10):
        start = time.monotonic()
        send("0")
        expect("): bench-0")
        edits.append(1000 * (time.monotonic() - start))
        send("\x7f")
        expect("): bench-")
    print(f"{size:,} commands, query edits: median {sorted(edits)[5]:.2f} ms, max {max(edits):.2f} ms")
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
    send("\x15\r")
    expect("READY> ")


def exercise(root):
    binary = Path(sys.argv[1]).resolve()
    env = dict(HOME=root, USER="alex", XDG_STATE_HOME=root, TERM="xterm", SSH_TTY="synthetic",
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
        send("echo synthe\x1br")
        expect("tic-needle")
        send("\x15\r")
        expect("READY> ")
        command("false")
        assert b"status=1" in command('echo status=$?')
        command(" echo leading-space-allowed")
        command("setopt histignorespace")
        command(" echo omitted")
        command("unsetopt histignorespace")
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
        assert " echo leading-space-allowed" in by_command, events
        assert not any("omitted" in s or "canary" in s for s in by_command)
        assert len(cli("search", "--success", "needle echo").splitlines()) == 1
        assert b"synthetic-needle" in cli("stats", "top")
        config = Path(root) / ".config/recursh/config.toml"
        config.parent.mkdir(parents=True, exist_ok=True)
        assert by_command["false"]["user"] == "alex"
        assert cli("search", "--user", "alex", "needle")
        send("\x12")
        expect("\x1b[?1049h")
        expect("F2 Setup")
        send("needle")
        send("\x04")
        expect("   repeats")
        send("\x00")
        expect("\x1b[?1049l")
        expect("): needle")
        config.write_text('[ui]\nstyle="compact"\n')
        send("\r")
        expect("READY> echo synthetic-needle")
        send("\x15\r")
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
        send("needle\x12")
        expect("): needle")
        send("\x1bOQ")
        assert b"\x1b[?1049h" not in expect("Picker settings")
        expect("Result columns")
        expect("Host")
        expect("Space change")
        send("\x07")
        expect("): needle")
        send("\t")
        assert b"\x1b[?1049h" not in expect("): echo synthetic-needle")
        send("\x1b[Z")
        assert b"\x1b[?1049h" not in expect("[global] echo synthetic-needle")
        send("\x1b[Z")
        expect("F2 Setup")
        send("\x1b[C")
        expect("READY> echo synthetic-needle")
        send("-edited")
        expect("-edited")
        # Clear the edit buffer without racing ZLE's interrupt handler.
        send("\x15\r")
        expect("READY> ")
        assert cli("history", "--json").count(b"synthetic-needle") == 1
        # While ZLE waits for a selection, another shell submits new executions.
        def capture(text, host="other"):
            stamp = str(time.time_ns() // 1000)
            fields = [text, "/other", "/other", host, "peer", "5.9",
                      "/bin/zsh", stamp, stamp, "0"]
            subprocess.run([binary, "__hook", "capture"], env=env,
                           input="\0".join(fields).encode(), check=True)

        for i in range(7):
            capture(f"echo short-probe-{i}")
        for options, count, key in [("", 5, "A"), ('compact_rows=2\ncompact_columns=[]\nposition="below"\n', 2, "B")]:
            config.write_text('[ui]\nstyle="compact"\ntheme="plain"\n' + options)
            send("short-probe\x12")
            frame = expect("): short-probe")
            assert frame.count(b"echo short-probe-") == count, frame
            assert b"> echo short-probe-6" in frame and b"\x1b[?1049h" not in frame
            send(("\x1b[" + key) * 6)
            expect("> echo short-probe-0")
            send("\x07")
            expect("READY> ")
            send("\x15\r")
            expect("READY> ")
        config.write_text('[ui]\nstyle="compact"\n')
        capture("paru -S opencode-bin")
        if "--autosuggest" in sys.argv:
            plugin = Path(sys.argv[sys.argv.index("--autosuggest") + 1]).resolve()
            command(f"source {shlex.quote(str(plugin))}")
            send("paru -S op")
            expect("encode-bin")
            send("\x1b[C")
            send("\x15\r")
            expect("READY> ")
            print("Zsh inline suggestion passed")
            return
        capture("git status")
        assert b"git status" in cli("search","git","--duration","0")
        capture("echo frequent-one")
        capture("echo frequent-one")
        capture("echo frequent-two")
        def suggest(prefix):
            return subprocess.check_output([binary,"__hook","suggest"],env=env,input=prefix.encode())
        assert suggest("paru -S op") == b"paru -S opencode-bin"
        assert suggest("echo frequent-") == b"echo frequent-one"
        assert not suggest(" echo frequent-")
        assert not suggest("")
        assert not suggest("echo 'lineone")
        capture("Git Status")
        capture("git submodule status")
        capture("git s-t-a")
        def search(*args):
            return [json.loads(row)["command"] for row in cli("search", "--json", *args).splitlines()]

        assert search("--mode", "fuzzy", "--limit", "2", "git sta") == ["git status", "Git Status"]
        assert search("--mode", "fuzzy", "Git Sta") == ["Git Status"]
        assert search("--mode", "smart", "git sta @other") == ["git submodule status", "Git Status", "git status"]
        assert search("gsts") == []
        assert search("--ranking", "recent", "--limit", "1", "frequent-") == ["echo frequent-two"]
        assert search("--ranking", "frequency", "--limit", "1", "frequent-") == ["echo frequent-one"]
        assert search("--ranking", "balanced", "--limit", "1", "frequent-") == ["echo frequent-one"]
        assert search("--ranking", "relevance", "git sta") == search("--mode", "fuzzy", "git sta")
        assert search("--ranking", "frequency", "--all", "frequent-").count("echo frequent-one") == 2
        assert search("--ranking", "balanced", "") == search("")
        capture("early restart", "remote")
        capture("early restart", "remote")
        capture("early restart")
        capture("codex app-server daemon restart")
        assert search("--ranking", "frequency", "--limit", "1", "restart @other") == ["codex app-server daemon restart"]
        assert search("--ranking", "frequency", "--limit", "1", "restart") == ["early restart"]
        send("frequent-\x12")
        expect("[global] (other): frequent-")
        send("\x1bOQ")
        expect("Picker settings")
        send("\x1b[B" * 13)
        expect("> Fuzzy ranking")
        send(" \r")
        expect("[global] (other): frequent-")
        send("\x1b[C")
        expect("READY> echo frequent-two")
        assert 'ranking = "recent"' in config.read_text()
        send("\x15\r")
        expect("READY> ")
        config.write_text('[ui]\nstyle="compact"\n')
        send("gsts\x12")
        expect("[global] (other): gsts")
        send("\x06")
        expect("[global literal]")
        send("\x06")
        expect("[global smart]")
        send("\x06\x1b[C")
        expect("READY> git status")
        send("\x15\r")
        expect("READY> ")

        capture("echo age-probe")
        assert search("duration:<100 exit:0..2 since:1h age-probe") == ["echo age-probe"]
        assert not search("duration:>=100 age-probe")
        send("age-probe since:3s \x12\x00")
        expect("F2 Setup")
        expect("No matching commands")
        send("\x07")
        expect("READY> ")
        send("\x15\r")
        expect("READY> ")

        long_command = "echo wrap-check " + "a" * 40 + " --last-argument"
        capture(long_command)
        send("wrap-check\x12")
        expect("): wrap-check")
        send("\x1bOR")
        expect("     --last-argument")
        send("?")
        expect("Command details")
        expect(long_command)
        expect("Directory")
        expect("/other")
        expect("c Copy command")
        send("c")
        expect("\x1b]52;c;" + base64.b64encode(long_command.encode()).decode() + "\x07")
        expect("     --last-argument")
        send("?")
        expect("Command details")
        send("\x1b")
        expect("     --last-argument")
        send("\x15\x1b[200~" + long_command + "\x1b[201~")
        expect(long_command)
        send("\r")
        expect("READY> " + long_command)
        send("\x15\r")
        expect("READY> ")
        capture("echo host-probe", socket.gethostname())
        capture("echo host-probe", "cedar")
        capture("echo host-probe", "amber")
        capture("echo host-probe", "luna")
        assert len(search("--all", "user:alex host-probe")) == 4
        assert not search("user:sam host-probe")
        for args in [("--host", "amber", "--host", "cedar", "host-probe"),
                     ("@amber @cedar host-probe",)]:
            hosts = [json.loads(row)["host"] for row in cli("search", "--json", "--all", *args).splitlines()]
            assert hosts == ["amber", "cedar"], hosts
        send("host-probe \x12")
        expect("): host-probe ")
        send("$us\x1b[C")
        expect("Tab user:alex")
        send("\t")
        expect("): host-probe user:alex ")
        send("\x17")
        expect("): host-probe ")
        send("@loc")
        expect("Tab @local")
        send("\r")
        expect(f"[local] ({socket.gethostname()[:12]}): host-probe")
        send("@glo\t")
        expect("[global] (luna): host-probe")
        send("\x1bOR")
        expect("F2 Setup")
        send("$")
        expect("Age or date range")
        expect("Run time in ms")
        send("\x1b[B\r")
        expect("Under 100 milliseconds")
        send("<100\t")
        expect("host-probe duration:<100 ")
        send("\x07")
        expect("READY> host-probe")
        send("\x15\r")
        expect("READY> ")
        send("host-probe \x12")
        expect("): host-probe ")
        send("$us\x1b[C")
        expect("Tab user:alex")
        send("\t")
        expect("): host-probe user:alex ")
        send("\x17")
        expect("): host-probe ")
        send("\x01abc")
        expect("): abchost-probe ")
        send("\x1b[D\x1b[C\x17")
        expect("): host-probe ")
        send("\x1b[F")
        send("wrong-word  ")
        expect("): host-probe wrong-word  ")
        send("\x17")
        expect("): host-probe ")
        send("@am")
        expect("Tab @amber")
        send("\t")
        expect("): host-probe @amber ")
        send("@c")
        expect("Tab @cedar")
        send("\t")
        expect("): host-probe @amber @cedar ")
        send("\x00")
        header = expect("Hostname")
        assert b"Command" in header and b"Age" in header and b"Duration" in header
        expect("F2 Setup")
        send("\x14")
        expect(" > echo ")
        send("\x14")
        expect("Hostname")
        send("\r")
        expect("READY> echo host-probe")
        send("\x15\r")
        expect("READY> ")
        send("host-probe\x12")
        expect("): host-probe")
        send("\x0famber ")
        expect("[x] Host  @amber")
        send("\x15cedar ")
        expect("[x] Host  @cedar")
        send("\r")
        expect("@amber, cedar: host-probe")
        send("\x1bOR\x04")
        expect("   repeats")
        send("\x07")
        expect("READY> host-probe")
        send("\x15\r")
        expect("READY> ")
        send("freshmarker\x12")
        expect("No matching commands")
        expect("(recursh): freshmarker")
        capture("echo freshmarker-one")
        expect("echo \x1b[4mfreshmarker\x1b[24m-one")
        capture("echo freshmarker-two")
        expect("echo \x1b[4mfreshmarker\x1b[24m-one")
        send("\x1bOR")
        expect("echo \x1b[4mfreshmarker\x1b[24m-two")
        expect("echo \x1b[4mfreshmarker\x1b[24m-one")
        send("\r")
        expect("READY> echo freshmarker-one")
        send("\x15\r")
        expect("READY> ")
        # Scope selection preserves the query and never inserts the scope into ZLE.
        send("freshmarker\x12")
        expect("[global] (other): freshmarker")
        send("\x0f")
        expect("Scope > ")
        expect("@other")
        send("THE\r")
        expect("@other: freshmarker")
        send("\x15synthetic-needle")
        expect("@other: synthetic-needle")
        send("\x1bOR")
        expect("No matching commands")
        send("\x1bOR\x15freshmarker")
        expect("@other: freshmarker")
        send("\x0fno-such-host")
        expect("No matching scopes")
        send("\x1b")
        expect("@other: freshmarker")
        send("\x0flocal\r")
        expect("[local] (recursh): freshmarker")
        send("\x0fglobal\r")
        expect("[global] (other): freshmarker")
        send("\r")
        expect("READY> echo freshmarker-two")
        send("\x15\r")
        expect("READY> ")
        assert b"bindkey " not in cli("init", "zsh", "--no-bind")
        assert cli("history", "--json") == cli("search", "--all", "--json")
        config.write_text("[ui\n")
        assert b"freshmarker" in cli("search", "freshmarker")
        send("\x12")
        expect("F2 Setup")
        send("\x07")
        expect("READY> ")
        assert config.read_text() == "[ui\n"
        config.write_text('[search]\nhosts=["amber","cedar"]\nmode="unknown"\n[ui]\nstyle="bad"\nfuture=true\n')
        send("host-probe\x12")
        expect("\x1b[?1049h")
        expect("@amber, cedar")
        send("\x07")
        expect("READY> host-probe")
        send("\x15\r")
        expect("READY> ")
        config.write_text('[ui]\nstyle="inline"\nlayout_key="ctrl-x"\nposition="below"\nprompt="find> "\ncontext="host-age"\n')
        send("freshmarker\x12")
        expect("[global] find> freshmarker")
        send("\x1bOQ")
        assert b"\x1b[?1049h" not in expect("Picker settings")
        send("\x07")
        expect("[global] find> freshmarker")
        expect("echo \x1b[4mfreshmarker\x1b[24m-two")
        expect("other")
        send("\x18\x1b[B")
        expect("> echo \x1b[4mfreshmarker\x1b[24m-one")
        send("\x07")
        expect("READY> freshmarker")
        send("\x15\r")
        expect("READY> ")
        config.write_text('[search]\nscope="local"\n[ui]\nstyle="expanded"\n')
        send("\x12")
        expect("\x1b[?1049h")
        expect("[local]")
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
            "atuin": json.dumps(dict(id="test", command="echo imported-atuin", hostname="desk:alex",
                    exit=0, timestamp="2023-11-14T22:13:23Z", duration_ns=1000))
        }.items():
            path = Path(root) / ("export-" + source)
            path.write_text(data)
            assert b"Would import 1" in cli("import", source, path, "--dry-run")
            assert b"Imported 1" in cli("import", source, path)
            assert b"1 duplicates" in cli("import", source, path)
        # Existing imports must retain their IDs across dependency upgrades.
        assert json.loads(cli("search", "--json", "imported-atuin"))["id"] == "13c280a187c3572bfe4ec00073f5ee62"
        assert search("user:alex imported-") == ["echo imported-atuin"]
        assert search("@desk $user:alex imported-") == ["echo imported-atuin"]
        assert not search("@desk user:sam imported-")
        assert len(cli("search", "imported-").splitlines()) == 4
        assert b"imported-atuin" in cli("search", "imported-", "--duration", "<100")
        assert b"imported-bash" not in cli("search", "imported-", "--duration", "<100")
        assert b"imported-zsh" in cli("search", "imported-", "--duration", "2s")
        assert b"imported-fish" not in cli("search", "imported-", "--exit", "<1")
        assert json.loads(cli("status", "--json"))["local"]["imported"] == 4
        assert b"4 imported" in cli("status")
        assert not cli("search", "@atlas")
        config.write_text('[ui]\nstyle="expanded"\n')
        command("export COLORTERM=truecolor")
        send("\x12")
        expect("F2 Setup")
        send("\x1bOQ")
        expect("Picker settings")
        expect("auto (off · SSH)")
        expect("Fuzzy ranking")
        send("\t")
        expect("> Age format")
        send("\x1b[Z")
        expect("> Renderer")
        send("\r")
        expect("F2 Setup")
        assert 'motion = "auto"' in config.read_text()
        send("\x07")
        expect("READY> ")
        config.write_text('[ui]\nstyle="compact"\ntheme="plain"\n')
        # A new import can move previously rejected rows to different positions.
        send("chooserrefresh\x12")
        expect("No matching commands")
        send("\x0f")
        expect("Scope > ")
        fixture = Path(root) / "chooser.ndjson"
        fixture.write_text(json.dumps(dict(id="chooser", command="echo chooserrefresh",
            cwd="/work", hostname="chooserhost", timestamp="2025-01-01T00:00:00Z",
            duration_ns=1000, exit=0)) + "\n")
        cli("import", "atuin", fixture)
        expect("@chooserhost")
        send("\x1b")
        expect("(chooserhost): chooserrefresh")
        send("\x07")
        expect("READY> ")
        send("\x15\r")
        expect("READY> ")
        for style in ("inline", "compact"):
            config.write_text(f'[ui]\nstyle="{style}"\nmotion="off"\n')
            capture("echo older-quiet")
            capture("echo quiet-probe")
            send("\x12")
            frame = expect("\x1b[?25h")
            prefix = "[global] " if style == "inline" else "[global] (recursh): "
            assert prefix.encode() in frame and b"quiet-probe" not in frame
            assert b"No matching commands" not in frame
            send("\t\x1b[C\r\x12")
            if style == "inline":
                line = "[global] echo quiet-probe"
                expect(line)
                expect("@other")
                expect("1/")
                expect(f"\x1b[{len(line)+1}G\x1b[?25h")
                send("\x12")
                expect("[global] echo older-quiet")
                send("\x13")
                expect("[global] echo quiet-probe")
                send("\x1b[D!")
                expect("[global] echo quiet-prob!e")
                send("\x05\x15")
                expect(prefix)
            else:
                expect("echo quiet-probe")
            send("echo quiet-")
            if style == "inline":
                expect("[global] echo quiet-\x1b[2mprobe\x1b[22m")
                gap = expect("\x1b[2m@other  ")
                age = expect("\x1b[22m")
                assert gap == b" " * (99 - len("[global] echo quiet-probe@other  ") - len(age))
            else:
                expect("): echo quiet-")
            send("\x15")
            expect(prefix)
            send("\x07")
            expect("READY> ")
        config.write_text('[ui]\nstyle="expanded"\nmotion="ambient"\ncolumns=["duration","exit","host","age"]\n')
        command("false")
        send("\x12")
        header = expect("Hostname")
        assert b"Duration" in header and b"Exit" in header and b"Age" in header
        results = header + expect("› ")
        assert b"\x1b[1m\x1b[31m!\x1b[39m> false" in results
        assert b"\x1b[38;2;" in results
        send("\x1bOQ")
        expect("Picker settings")
        send("\x1b[B\x1b[B \x1b[B\x1b[D")
        expect("Started (UTC)")
        assert 'motion="ambient"' in config.read_text()
        send("sS\r")
        expect("Started (UTC)")
        assert 'motion="fine"' in config.read_text()
        assert 'age = "iso"' in config.read_text()
        # Enter persists the preview across picker restarts.
        send("\x07")
        expect("READY> ")
        send("\x12")
        expect("Started (UTC)")
        # Opening Setup again discovers new files. Escape restores the original colours.
        themes = config.parent / "themes"
        themes.mkdir()
        (themes / "dusk.toml").write_text(
            'background="#123456"\nforeground="#ffffff"\naccent="#ffaabb"\nselection="#abcdef"\n')
        send("\x1bOQ")
        expect("Picker settings")
        send("sS\x1b[B\x1b[D")
        expect("\x1b[48;2;18;52;86m")
        expect("dusk")
        send("\x1b")
        expect("Started (UTC)")
        assert "dusk" not in config.read_text()
        send("\x07")
        expect("READY> ")
        config.write_text('[ui]\nstyle="expanded"\n')
        send("\x12")
        expect("\x1b[48;2;")
        expect("› ")
        send("needle")
        expect("› needle")
        send("\x1bOR")
        expect("\x1b[?1049l")
        expect("\x1b[48;2;")
        send("\r")
        expect("READY> echo synthetic-needle")
        send("\x15\r")
        expect("READY> ")
        config.write_text('[search]\nmode="smart"\n[ui]\nstyle="compact"\ntheme="plain"\n')
        send("needle\x12")
        frame = expect("[global smart]")
        assert b"echo synthetic-needle" in frame
        assert b"\x1b[48;2;" not in frame and b"\x1b[4m" not in frame
        fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 6, 34, 0, 0))
        expect("[global smart]")
        send("\x1bOQ")
        panel = expect("> Renderer")
        assert b"Picker settings" in panel and b"\x1b[?1049h" not in panel
        send("\x1b[B" * 6)
        expect("> Initial layout")
        send("\r")
        expect("echo synthetic-needle")
        fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 100, 0, 0))
        # The settings preview can also contain the command. Wait for a
        # result row wider than the old viewport before sending Ctrl-G.
        expect("echo synthetic-needle" + " " * 34)
        expect("[global smart]")
        send("\x07")
        expect("READY> needle")
        send("\x15\r")
        expect("READY> ")
        config.write_text('[ui]\nstyle="expanded"\n')
        command("export NO_COLOR=1")
        send("\x12")
        assert b"\x1b[48;2;" not in expect("F2 Setup")
        send("\x1b")
        expect("READY> ")
        command("unset NO_COLOR")
        # Session gating decides whether the picker draws pixel graphics at all,
        # so exercise the composition rather than the unit matrix alone.
        config.write_text('[ui]\nstyle="expanded"\n')
        command("export COLORTERM=truecolor")

        def picker_frame():
            send("\x12")
            head = expect("F2 Setup")
            send("\x1b")
            return head + b"F2 Setup" + expect("READY> ")

        # Local, no multiplexer and no SSH: pixel graphics, removed again on exit.
        command("unset SSH_TTY TMUX; export TERM=xterm-kitty")
        frame = picker_frame()
        assert b"\x1b_Ga=T,f=24," in frame, frame[-600:]
        assert b"\x1b_Ga=d,d=I," in frame, frame[-600:]
        # A multiplexer never passes pixel graphics through.
        command("unset SSH_TTY; export TMUX=1")
        assert b"\x1b_Ga=T,f=24," not in picker_frame()
        # Auto motion stays still over SSH.
        command("unset TMUX; export SSH_TTY=synthetic")
        assert b"\x1b_Ga=T,f=24," not in picker_frame()
        # An explicit Fine choice still overrides Auto.
        config.write_text('[ui]\nstyle="expanded"\nmotion="fine"\n')
        assert b"\x1b_Ga=T,f=24," in picker_frame()
        config.write_text('[ui]\nstyle="expanded"\n')
        command("unset TMUX; export TERM=xterm SSH_TTY=synthetic")
        for key, label in [("?", "Command details"), ("\x1bOQ", "Picker settings")]:
            for op in ["purge", "lock"]:
                command("echo modal-check")
                item = json.loads(cli("search", "--json", "--limit", "1", "modal-check"))
                send("modal-check\x12")
                expect("F2 Setup")
                send(key)
                expect(label)
                if op == "purge":
                    cli("purge", "--event", item["id"])
                else:
                    cli("lock")
                expect("\x1b[?1049l")
                expect("Recursh unavailable")
                send("\x15\r")
                expect("READY> ")
                if op == "lock":
                    send("recursh unlock\r")
                    expect("Passphrase:")
                    send("synthetic testing only\r")
                    expect("READY> ")
        plugin = Path("/usr/share/zsh/plugins/zsh-autosuggestions/zsh-autosuggestions.zsh")
        if plugin.exists():
            command("source " + str(plugin))
            assert b"STRATEGY-recursh" in command("printf 'STRATEGY-%s\\n' $ZSH_AUTOSUGGEST_STRATEGY[1]")
            command("ZSH_AUTOSUGGEST_STRATEGY=(recursh)")
            # Only Recursh has these rows. ZLE has never seen the full commands.
            capture("paru -Syyu")
            capture("paru -Syyu")
            capture("paru -Q")
            send("par")
            expect("u -Syyu")
            send("\x15\r")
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
