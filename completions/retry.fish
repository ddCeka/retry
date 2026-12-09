# Fish completion for retry

function __fish_retry_needs_command
    set -l cmd (commandline -opc)
    set -e cmd[1]
    set -l skip_next 0

    for arg in $cmd
        if test $skip_next -eq 1
            set skip_next 0
            continue
        end

        switch $arg
            case '--'
                return 1
            case '-d' '--delay' '-j' '--jitter' '-m' '--message' '-t' '--times' '-u' '--until' '-w' '--while'
                set skip_next 1
            case '-*'
                continue
            case '*'
                return 1
        end
    end

    return 0
end

function __fish_retry_subcommand
    set -l cmd (commandline -opc)
    set -e cmd[1]
    set -l skip_next 0
    set -l found 0
    set -l subcmd

    for arg in $cmd
        if test $found -eq 1
            set -a subcmd $arg
            continue
        end

        if test $skip_next -eq 1
            set skip_next 0
            continue
        end

        switch $arg
            case '--'
                set found 1
            case '-d' '--delay' '-j' '--jitter' '-m' '--message' '-t' '--times' '-u' '--until' '-w' '--while'
                set skip_next 1
            case '-*'
                continue
            case '*'
                set found 1
                set -a subcmd $arg
        end
    end

    string join ' ' -- $subcmd (commandline -ct)
end

complete -c retry -f

# Flags
complete -c retry -n __fish_retry_needs_command -s d -l delay -r -d 'Seconds to delay between attempts'
complete -c retry -n __fish_retry_needs_command -s j -l jitter -r -d 'Maximum random jitter in seconds'
complete -c retry -n __fish_retry_needs_command -s m -l message -r -d 'Custom command name in status messages'
complete -c retry -n __fish_retry_needs_command -s q -l quiet -d 'Suppress retry status messages'
complete -c retry -n __fish_retry_needs_command -s t -l times -r -d 'Maximum number of attempts (-1 for infinite)'
complete -c retry -n __fish_retry_needs_command -s u -l until -x -a 'success fail true false' -d 'Exit criteria that stop retrying'
complete -c retry -n __fish_retry_needs_command -s w -l while -x -a 'success fail true false' -d 'Exit criteria that continue retrying'
complete -c retry -n __fish_retry_needs_command -s h -l help -d 'Print help'
complete -c retry -n __fish_retry_needs_command -s V -l version -d 'Print version'
complete -c retry -n __fish_retry_needs_command -a '(__fish_complete_command)'
complete -c retry -n 'not __fish_retry_needs_command' -a '(__fish_complete_subcommand --commandline (__fish_retry_subcommand))'
