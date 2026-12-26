# tadd shell integration for fish.
#
# Add this line to ~/.config/fish/config.fish:
#     source /path/to/tadd/shell/tadd.fish
#
# Emits OSC 133 markers for the tadd command-block journal:
#   fish_prompt   -> A (prompt start)
#   fish_preexec  -> B;cmd=<command> + C (command/output start)
#   fish_postexec -> D;<exit code>
# Event handlers are used so the user's fish_prompt/fish_right_prompt are
# never overridden.
#
# fish 4.0+ has native OSC 133 marking (the "mark-prompt" feature): when it is
# enabled fish already emits A/B/C/D itself, so we stay out of the way and do
# not emit duplicate markers.

if status features 2>/dev/null | string match -qr '^mark-prompt\s+on'
    set -g __tadd_integration_loaded 1
else if not set -q __tadd_integration_loaded
    set -g __tadd_integration_loaded 1
    set -g __tadd_at_prompt 0

    function __tadd_emit_prompt_start --on-event fish_prompt
        # fish may emit fish_prompt again for redraws (resize/terminal query):
        # only the transition into a prompt opens a new block.
        if test "$__tadd_at_prompt" = 1
            return
        end
        set -g __tadd_at_prompt 1
        printf '\e]133;A\e\\'
    end

    function __tadd_emit_preexec --on-event fish_preexec
        set -g __tadd_at_prompt 0
        set -l __tadd_cmd (string replace -r '[\r\n]+' ' ' -- "$argv[1]")
        if test -n "$__tadd_cmd"
            printf '\e]133;B;cmd=%s\e\\' "$__tadd_cmd"
        end
        printf '\e]133;C\e\\'
    end

    function __tadd_emit_postexec --on-event fish_postexec
        set -l __tadd_ec $status
        set -g __tadd_at_prompt 0
        printf '\e]133;D;%s\e\\' "$__tadd_ec"
    end
end
