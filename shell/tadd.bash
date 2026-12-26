# tadd shell integration for bash.
#
# Add this line to ~/.bashrc:
#     source /path/to/tadd/shell/tadd.bash
#
# Emits OSC 133 markers for the tadd command-block journal:
#   PROMPT_COMMAND wrapper -> D;<exit code> of the previous command, then A
#   DEBUG trap             -> B;cmd=<command> + C before the command runs
# Any pre-existing PROMPT_COMMAND is preserved and run inside the wrapper.

__tadd_prompt_command() {
    local __tadd_ec=$?
    __tadd_in_prompt=1
    if [[ -n "${__tadd_old_prompt_command:-}" ]]; then
        eval "$__tadd_old_prompt_command"
    fi
    __tadd_in_prompt=
    printf '\033]133;D;%s\033\\' "$__tadd_ec"
    printf '\033]133;A\033\\'
    __tadd_armed=1
    return "$__tadd_ec"
}

__tadd_debug_trap() {
    local __tadd_ec=$?
    if [[ -z "${__tadd_in_prompt:-}" && -n "${__tadd_armed:-}" ]]; then
        __tadd_armed=
        local __tadd_cmd=${BASH_COMMAND//$'\n'/ }
        printf '\033]133;B;cmd=%s\033\\' "$__tadd_cmd"
        printf '\033]133;C\033\\'
    fi
    return "$__tadd_ec"
}

__tadd_old_prompt_command="${PROMPT_COMMAND:-}"
trap '__tadd_debug_trap' DEBUG
PROMPT_COMMAND="__tadd_prompt_command"
