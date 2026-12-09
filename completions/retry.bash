# Bash completion for retry

_retry() {
    local cur prev words cword
    _init_completion || return

    local i=1 cmd_index=0
    while [[ $i -lt $cword ]]; do
        case "${words[$i]}" in
            --)
                cmd_index=$((i + 1))
                break
                ;;
            -d|--delay|-j|--jitter|-m|--message|-t|--times|-u|--until|-w|--while)
                ((i += 2))
                ;;
            -*)
                ((i++))
                ;;
            *)
                cmd_index=$i
                break
                ;;
        esac
    done

    if [[ $cmd_index -gt 0 && $cword -ge $cmd_index ]]; then
        if [[ $cword -eq $cmd_index ]]; then
            COMPREPLY=($(compgen -c -- "$cur"))
        elif declare -F _command_offset >/dev/null; then
            _command_offset "$cmd_index"
        else
            COMPREPLY=($(compgen -f -- "$cur"))
        fi
        return
    fi

    case "$prev" in
        -d|--delay|-j|--jitter|-t|--times)
            return
            ;;
        -m|--message)
            return
            ;;
        -u|--until|-w|--while)
            local prefix="" current="$cur"
            if [[ "$cur" == *,* ]]; then
                prefix="${cur%,*},"
                current="${cur##*,}"
            fi
            local suggestions
            suggestions=$(compgen -W "success fail true false" -- "$current")
            COMPREPLY=($(printf "${prefix}%s\n" $suggestions))
            return
            ;;
    esac

    if [[ "$cur" == -* ]]; then
        COMPREPLY=($(compgen -W "-d --delay -j --jitter -m --message -q --quiet -t --times -u --until -w --while -h --help -V --version" -- "$cur"))
    else
        COMPREPLY=($(compgen -c -- "$cur"))
    fi
}

complete -F _retry retry
