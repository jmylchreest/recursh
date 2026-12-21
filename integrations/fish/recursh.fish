status is-interactive; or return
set -g _recursh_bin (command -s recursh); or return
command $_recursh_bin __hook initialize; or return
set -gx RECURSH_SESSION "$fish_pid-"(random)"-"(random)
set -g RECURSH_SKIPPED 0

function _recursh_pre --on-event fish_preexec
    set -e _recursh_pwd
    set -q RECURSH_PRIVATE; and return
    string match -qr '^\s' -- "$argv[1]"; and return
    set -g _recursh_pwd "$PWD"
    set -g _recursh_real (pwd -P)
end

function _recursh_post --on-event fish_postexec
    set -l rc $status
    set -q _recursh_pwd; or return
    set -q RECURSH_PRIVATE; and return
    # Fish math can emit fractional digits for a 16-digit epoch. Keep the
    # arithmetic in milliseconds and append the microsecond zeros as text.
    set -l seconds (date +%s)
    set -l ended "$seconds"000000
    set -l started (math -s0 "round($seconds * 1000 - $CMD_DURATION)")000
    builtin printf '%s\0%s\0%s\0%s\0%s\0%s\0%s\0%s\0%s\0%s' \
        "$argv[1]" "$_recursh_pwd" "$_recursh_real" "$hostname" "$RECURSH_SESSION" \
        "$version" (status fish-path) "$started" "$ended" "$rc" |
        command $_recursh_bin __hook capture --shell fish 2>/dev/null
    or begin
        set -g RECURSH_LAST_SKIP $status
        set -g RECURSH_SKIPPED (math $RECURSH_SKIPPED + 1)
    end
end

function recursh-search
    set -l result (commandline | string collect -N | string replace -r '\n$' '' | string collect)
    set -l hit (builtin printf %s "$result" | command $_recursh_bin __hook select | string collect -N)
    if test -n "$hit"
        commandline -r -- "$hit"
        commandline -C (string length -- "$hit")
    end
    commandline -f repaint
end
bind \cr recursh-search

function recursh-complete
    set -q RECURSH_PRIVATE; and return
    set -l prefix (commandline | string collect)
    test -n "$prefix"; or return
    set -l hit (builtin printf %s "$prefix" | command $_recursh_bin __hook suggest 2>/dev/null | string collect -N)
    if test -n "$hit"
        commandline -r -- "$hit"
        commandline -C (string length -- "$hit")
    end
end
bind \er recursh-complete
