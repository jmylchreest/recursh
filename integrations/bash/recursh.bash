[[ $- == *i* && -n $EPOCHREALTIME ]] || return 0
_recursh_bin=$(type -P recursh) || return 1
"$_recursh_bin" __hook initialize || return 1
export RECURSH_SESSION="$$-$EPOCHREALTIME-$RANDOM"
RECURSH_SKIPPED=0
_recursh_last=
_recursh_prompt() {
  local rc=$? now=$EPOCHREALTIME line cmd HISTTIMEFORMAT=
  line=$(builtin history 1)
  if [[ -n $_recursh_last && $line != "$_recursh_last" && ! -v RECURSH_PRIVATE && ! -v _recursh_private && $line =~ ^[[:space:]]*[0-9]+[[:space:]*][[:space:]](.*)$ ]]; then
    cmd=${BASH_REMATCH[1]}
    if [[ -n $cmd && $cmd != [[:space:]]* ]]; then
      builtin printf '%s\0%s\0%s\0%s\0%s\0%s\0%s\0%s\0%s\0%s' \
        "$cmd" "$_recursh_pwd" "$_recursh_real" "$HOSTNAME" "$RECURSH_SESSION" \
        "$BASH_VERSION" "$BASH" "${_recursh_start//[.,]/}" "${now//[.,]/}" "$rc" |
        "$_recursh_bin" __hook capture --shell bash 2>/dev/null || { RECURSH_LAST_SKIP=$?; ((++RECURSH_SKIPPED)); }
    fi
  fi
  _recursh_last=$line
  _recursh_pwd=$PWD
  _recursh_real=$(pwd -P)
  _recursh_start=$EPOCHREALTIME
  if [[ -v RECURSH_PRIVATE ]]; then _recursh_private=1; else unset _recursh_private; fi
  return "$rc"
}
_recursh_search() {
  local result
  result=$(builtin printf '%s' "$READLINE_LINE" | "$_recursh_bin" __hook select && builtin printf '.') || return 0
  result=${result%.}
  if [[ -n $result ]]; then
    READLINE_LINE=$result
    READLINE_POINT=${#result}
  fi
}
[[ ${PROMPT_COMMAND[*]} == *_recursh_prompt* ]] || PROMPT_COMMAND=(_recursh_prompt "${PROMPT_COMMAND[@]}")
bind -x '"\C-r":_recursh_search'

_recursh_suggest() {
  [[ ! -v RECURSH_PRIVATE && -n $1 && $1 != [[:space:]]* ]] || return 1
  builtin printf '%s' "$1" | "$_recursh_bin" __hook suggest 2>/dev/null
}
_recursh_complete() {
  local hit
  hit=$(_recursh_suggest "$READLINE_LINE") || return 0
  if [[ -n $hit ]]; then
    READLINE_LINE=$hit
    READLINE_POINT=${#hit}
  fi
}
bind -x '"\er":_recursh_complete'
if [[ -n ${BLE_VERSION-} && ${RECURSH_AUTOSUGGEST:-1} != 0 ]] && ((_ble_version >= 400)); then
  function ble/complete/auto-complete/source:recursh {
    local hit
    hit=$(_recursh_suggest "$_ble_edit_str") || return 1
    [[ $hit == "$_ble_edit_str"?* ]] || return 1
    ble/complete/auto-complete/enter h 0 "${hit:${#_ble_edit_str}}" '' "$hit"
  }
  ble/util/import/eval-after-load core-complete '
    ble/array#remove _ble_complete_auto_source recursh
    ble/array#unshift _ble_complete_auto_source recursh'
fi
