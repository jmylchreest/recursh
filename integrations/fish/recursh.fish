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
    set -l ended (date +%s)000000
    set -l started (math "$ended - $CMD_DURATION * 1000")
    builtin printf '%s\0%s\0%s\0%s\0%s\0%s\0%s\0%s\0%s\0%s' \
        "$argv[1]" "$_recursh_pwd" "$_recursh_real" "$hostname" "$RECURSH_SESSION" \
        "$version" (status fish-path) "$started" "$ended" "$rc" |
        command $_recursh_bin __hook capture --shell fish 2>/dev/null
    or set -g RECURSH_SKIPPED (math $RECURSH_SKIPPED + 1)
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
