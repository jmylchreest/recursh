[[ -o interactive ]] || return 0
typeset -g _recursh_bin=${commands[recursh]:A}
[[ -x $_recursh_bin && -f $_recursh_bin ]] || return 1
command "$_recursh_bin" __hook initialize || return 1
autoload -Uz add-zsh-hook
zmodload zsh/datetime || return 1
typeset -g _recursh_session="${$}-${EPOCHREALTIME}-${RANDOM}"
export RECURSH_SESSION=$_recursh_session
typeset -g _recursh_exe=${commands[zsh]:-zsh}
[[ -L /proc/$$/exe ]] && _recursh_exe=${${:-/proc/$$/exe}:A}
typeset -g _recursh_line='' _recursh_start _recursh_pwd _recursh_real
typeset -gi RECURSH_SKIPPED=0

_recursh_preexec() {
  emulate -L zsh
  _recursh_line=''
  [[ -z ${RECURSH_PRIVATE+x} && $1 == *[^[:space:]]* && ( ! -o histignorespace || $1 != [[:space:]]* ) ]] || return 0
  _recursh_line=$1
  typeset -gi _recursh_start=$(( EPOCHREALTIME * 1000000 ))
  _recursh_pwd=$PWD
  _recursh_real=${PWD:A}
}

_recursh_precmd() {
  local rc=$?
  emulate -L zsh
  local line=$_recursh_line
  _recursh_line=''
  [[ -n $line && -z ${RECURSH_PRIVATE+x} ]] || return 0
  local -i ended=$(( EPOCHREALTIME * 1000000 ))
  # Builtin output stays in the pipe and never enters an external process's argv.
  builtin printf '%s\0%s\0%s\0%s\0%s\0%s\0%s\0%s\0%s\0%s' \
    "$line" "$_recursh_pwd" "$_recursh_real" "$HOST" "$_recursh_session" \
    "$ZSH_VERSION" "$_recursh_exe" "$_recursh_start" "$ended" "$rc" |
    command "$_recursh_bin" __hook capture 2>/dev/null || { RECURSH_LAST_SKIP=$?; (( ++RECURSH_SKIPPED )); }
  return 0
}

_recursh_pick() {
  emulate -L zsh
  local result
  result=$(builtin printf '%s' "$BUFFER" | command "$_recursh_bin" __hook select && builtin printf '.') || {
    zle -M 'Recursh unavailable. Check recursh status.'
    return 0
  }
  result=${result%.}
  if [[ -n $result ]]; then
    BUFFER=$result
    CURSOR=${#BUFFER}
  fi
  zle reset-prompt
}

add-zsh-hook preexec _recursh_preexec
add-zsh-hook precmd _recursh_precmd
zle -N recursh-search _recursh_pick
bindkey '^R' recursh-search

_zsh_autosuggest_strategy_recursh() {
  emulate -L zsh
  suggestion=''
  [[ -z ${RECURSH_PRIVATE+x} && -n $1 && $1 != [[:space:]]* ]] || return 0
  suggestion=$(builtin printf '%s' "$1" | command "$_recursh_bin" __hook suggest 2>/dev/null) || suggestion=''
}
_recursh_complete() {
  emulate -L zsh
  local suggestion
  _zsh_autosuggest_strategy_recursh "$BUFFER"
  if [[ -n $suggestion ]]; then
    BUFFER=$suggestion
    CURSOR=${#BUFFER}
  fi
}
zle -N recursh-complete _recursh_complete
bindkey '^[r' recursh-complete
if [[ ${RECURSH_AUTOSUGGEST:-1} != 0 ]]; then
  (( ${+ZSH_AUTOSUGGEST_STRATEGY} )) || typeset -ga ZSH_AUTOSUGGEST_STRATEGY=(history)
  ZSH_AUTOSUGGEST_STRATEGY=(recursh ${${=ZSH_AUTOSUGGEST_STRATEGY}:#recursh})
fi
