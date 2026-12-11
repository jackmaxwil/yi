# yi(1) bash completion. Static: lexopt has no generator (X10).
_yi() {
    local commands='ask rpc acp undo lanes trust gate fetch catalog models doctor gc debug why plan todo watch memory secret sessions stats serve host relay worker console tui version update plugin local login logout setup mcp tool attach bind daemon'
    local flags='--help --version --model --system --thinking --json --no-deltas --no-tools --yolo --auto --confirm --allow-write --scope --deny-write --deny-read --deny-url --allow --name --tokens --session-dir --cwd --here --isolation --fix --binary --if-running --accept-kernel-loss --socket --relay --headless --lanes --solo --keys --control --frames --faux --record --snap --size --eval --deadline --continue --session --schema --check --match --replay --since --by --top --role --tls-host --on --show'
    local word=${COMP_WORDS[COMP_CWORD]}
    if [[ $word == -* ]]; then
        COMPREPLY=($(compgen -W "$flags" -- "$word"))
        return
    fi
    case ${COMP_WORDS[1]} in
        sessions)
            if [[ $COMP_CWORD == 2 ]]; then
                COMPREPLY=($(compgen -W 'list show rm' -- "$word"))
                return
            fi
            ;;
        host)
            if [[ $COMP_CWORD == 2 ]]; then
                COMPREPLY=($(compgen -W 'pair forget connect' -- "$word"))
                return
            fi
            ;;
        daemon)
            if [[ $COMP_CWORD == 2 ]]; then
                COMPREPLY=($(compgen -W 'pair status unpair' -- "$word"))
                return
            fi
            ;;
        worker)
            if [[ $COMP_CWORD == 2 ]]; then
                COMPREPLY=($(compgen -W 'replace' -- "$word"))
                return
            fi
            ;;
        daemon)
            if [[ $COMP_CWORD == 2 ]]; then
                COMPREPLY=($(compgen -W 'send status upgrade remove checkout' -- "$word"))
                return
            fi
            ;;
    esac
    if [[ $COMP_CWORD == 1 ]]; then
        COMPREPLY=($(compgen -W "$commands" -- "$word"))
    fi
}
complete -F _yi yi
