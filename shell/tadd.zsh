# tadd shell integration for zsh.
#
# Add this line to ~/.zshrc:
#     source /path/to/tadd/shell/tadd.zsh
#
# Emits OSC 133 markers for the tadd command-block journal:
#   precmd  -> D;<exit code> then A (prompt start)
#   preexec -> B;cmd=<command> + C (command/output start)

__tadd_precmd() {
    local __tadd_ec=$?
    printf '\033]133;D;%s\033\\' "$__tadd_ec"
    printf '\033]133;A\033\\'
}

__tadd_preexec() {
    local __tadd_cmd=${1//$'\n'/ }
    if [[ -n "$__tadd_cmd" ]]; then
        printf '\033]133;B;cmd=%s\033\\' "$__tadd_cmd"
    fi
    printf '\033]133;C\033\\'
}

autoload -Uz add-zsh-hook 2>/dev/null
if (( $+functions[add-zsh-hook] )); then
    add-zsh-hook precmd __tadd_precmd
    add-zsh-hook preexec __tadd_preexec
fi
