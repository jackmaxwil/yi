#compdef yi
# yi(1) zsh completion. Static: lexopt has no generator (X10).
_yi() {
    local -a commands flags
    commands=(
        'ask:run one turn and print the answer'
        'rpc:speak the Pi JSON-RPC protocol on stdio'
        'acp:speak ACP v2 on stdio'
        'undo:restore the files the last turn changed'
        'lanes:list the lane slots, or reap one'
        'trust:trust this repository, or list or revoke'
        'gate:say whether a command would run, and why'
        'fetch:resolve one URL through the wall'
        'catalog:show or refresh the model catalog'
        'models:suggest models per role from OpenRouter benchmarks'
        'doctor:check session invariants, --fix repairs'
        'gc:preview the retention sweep, --fix runs it'
        'debug:info, paths, config, profile, trace, select'
        'why:trace a line or a todo back to its goal'
        'plan:plan ops as the owner'
        'todo:print the newest todo list'
        'watch:list, inspect, probe, or cancel durable watchers'
        'memory:list, search, import or forget memories'
        'secret:add, list or remove a stored secret'
        'sessions:list, show, or remove stored sessions'
        'stats:tools and tokens of a session, or a rollup'
        'serve:run the session daemon'
        'host:pair with a host by its code, forget it, connect to it, or write its yi-host file'
        'daemon:show a pairing code or the relay status on this host, or unpair a client'
        'relay:join paired hosts and laptops by rendezvous id; holds no keys'
        'worker:swap a running worker for a fresh binary'
        'console:open the workspace shell'
        'tui:open the solo terminal UI'
        'version:print the version'
        'update:replace this install from the latest release'
        'plugin:list, add, remove or sync pinned programs'
        'local:install, start, stop or remove a local inference engine'
        'login:store a provider credential'
        'logout:remove a provider credential'
        'setup:choose a model and a permission mode'
        'mcp:one-shot MCP client calls, under mcp.enabled'
        'tool:import a project'\''s just recipes as exec tools'
    )
    flags=(
        '--help[print this table (also -h)]'
        '--version[print the version]'
        '--model[the model, over the configured one]:provider/id:'
        '--system[extra system prompt]:text:'
        '--thinking[off, minimal, low, medium, high, xhigh, max]:level:(off minimal low medium high xhigh max)'
        '--json[print JSON lines (the event stream, for ask)]'
        '--no-deltas[with ask --json: drop the per-token message_update lines]'
        '--no-tools[with ask: offer the model no tools]'
        '--yolo[run without permission prompts]'
        '--auto[let the policy judge each call (the default)]'
        '--confirm[ask before every write or command]'
        '--allow-write[let the sandbox write dir too; repeatable]:dir:_files -/'
        '--scope[with ask or acp: confine writes in the tree to this glob; repeatable]:glob:'
        '--deny-write[with ask or acp: wall off writes under path; repeatable]:path:_files'
        '--deny-read[with ask or acp: wall off reads and writes under path; a file git holds is refused at launch; repeatable]:path:_files'
        '--deny-url[with ask or acp: wall off fetches of this URL prefix; repeatable]:prefix:'
        '--allow[with ask or acp: pre-approve the calls this permissions.allow rule names; repeatable]:rule:'
        '--name[with ask or acp: store a new session under this title]:title:'
        '--tokens[with ask or acp: run no tool call or model request past n fresh tokens]:n:'
        '--session-dir[session storage root]:dir:_files -/'
        '--cwd[working directory]:dir:_files -/'
        '--here[work in this directory and claim no lane]'
        '--isolation[with ask or acp: worktree claims a lane even with lanes off; none is --here]:kind:'
        '--fix[let doctor or gc change what it reports]'
        '--binary[with worker replace: the built yi to serve from now on]:path:_files'
        '--if-running[with worker replace: no daemon is a success]'
        '--accept-kernel-loss[with worker replace: a kernel variable that cannot be saved no longer holds the upgrade back]'
        '--socket[daemon socket path]:path:_files'
        '--relay[with serve: wait at the relay so paired laptops reach this daemon]'
        '--headless[drive the tui or console without a terminal]'
        '--lanes[claim a lane in a headless or cassette run]'
        '--solo[bare yi opens the tui, not the console]'
        '--keys[headless key script]:file:_files'
        '--control[drive an interactive run from a socket]:socket:_files'
        '--frames[headless frame dump directory]:dir:_files -/'
        '--faux[replay a reply cassette, no model call]:file:_files'
        '--record[record the headless drive as an asciicast]:file:_files'
        '--snap[one still frame of the headless drive]:file:_files'
        '--size[headless screen size, 80x24 by default]:COLSxROWS:'
        '--eval[an eval harness run, which reads YI_LEVERS]'
        '--deadline[wall-clock limit for the run]:secs:'
        '--continue[resume the newest session for this directory]'
        '--session[resume this session]:id:'
        '--schema[answer JSON valid against this schema]:schema:_files'
        '--check[after ask: probe, then re-prompt until this command exits 0]:command:_command_names -e'
        '--since[after stats: fold the sessions of this window]:span:'
        '--by[after stats: group by model, upstream, day, prices, plan or skills]:axis:'
        '--top[after stats: list the n costliest sessions]:n:'
        '--tls-host[print the negotiated TLS group a host presents]:host:'
        '--role[after models recommend: only this role]:role:'
    )
    _arguments -C $flags '1: :->command' '*:: :->rest'
    case $state in
        command) _describe 'command' commands ;;
        rest)
            case $words[1] in
                sessions) _values 'subcommand' list show rm ;;
                host) _values 'subcommand' pair forget connect file ;;
                daemon) _values 'subcommand' pair status unpair ;;
                worker) _values 'subcommand' replace ;;
            esac
            ;;
    esac
}
_yi "$@"
