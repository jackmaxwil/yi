/// Invariant: the list offers what [`crate::input::handle_slash`] routes, plus `learn`, a prompt.
pub(crate) const SLASH_COMMANDS: [(&str, &str); 32] = [
    ("new", "start a session"),
    ("undo", "restore the last turn's files"),
    ("quit", "leave the session"),
    ("tree", "open the entry tree"),
    ("editor", "edit the draft in an editor"),
    (
        "advise",
        "get a second opinion, on a question or the latest work",
    ),
    ("plan", "open a plan"),
    ("plantree", "show the plan tree"),
    ("goal", "set the session goal"),
    ("agents", "show the agents"),
    ("mcp", "manage MCP servers"),
    ("plugins", "install and manage plugins"),
    ("model", "choose a model"),
    ("permissions", "show the permission mode"),
    ("compact", "compact the session"),
    ("sessions", "list sessions"),
    ("pin", "pin or unpin this session atop every list"),
    ("lanes", "show the lanes"),
    ("land", "land the lane"),
    ("discard", "discard the lane"),
    ("heartbeat", "show the heartbeat"),
    ("watch", "list, check, or cancel durable watchers"),
    ("todo", "show the todo list"),
    ("theme", "choose a theme"),
    ("learn", "read a skill"),
    ("queue", "run a message after this turn"),
    ("quota", "show subscription quota and when it resets"),
    ("recap", "say where the work stands and what comes next"),
    ("host", "list machines boxes can start on, or pick one"),
    ("update", "install the latest release and restart onto it"),
    ("reload", "load this session, project or all of Yi again"),
    (
        "local",
        "install, start, stop or remove a local inference engine",
    ),
];

#[cfg(test)]
mod tests {
    use super::SLASH_COMMANDS;

    #[test]
    fn slash_table_covers_every_runtime_verb() {
        assert!(
            yi_runtime::slash::SESSION_VERBS
                .iter()
                .chain(std::iter::once(&"sessions"))
                .all(|v| SLASH_COMMANDS.iter().any(|(name, _)| name == v))
        );
    }

    #[test]
    fn mcp_slash_command_is_offered_with_its_slash() {
        assert!(
            SLASH_COMMANDS
                .iter()
                .any(|(name, _)| format!("/{name}") == "/mcp")
        );
    }
}
