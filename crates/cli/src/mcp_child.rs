/// `yi mcp --json <args>` as a child of this binary; its `error:` line is the failure text.
pub(crate) fn run_yi_mcp(args: &[&str]) -> Result<String, String> {
    let owned: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    run_yi_mcp_child(true, &owned)
}

pub(crate) fn run_yi_mcp_child(json: bool, args: &[String]) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    #[expect(
        clippy::disallowed_methods,
        reason = "every MCP call goes out through the one-shot CLI, never a held socket"
    )]
    let output = {
        let mut command = std::process::Command::new(exe);
        command.arg("mcp");
        if json {
            command.arg("--json");
        }
        command
            .args(args)
            .output()
            .map_err(|error| error.to_string())?
    };
    if !output.status.success() {
        let raw = String::from_utf8_lossy(&output.stderr);
        let trimmed = raw.trim();
        let message = trimmed.strip_prefix("error: ").unwrap_or(trimmed);
        return Err(if message.is_empty() {
            format!("yi mcp exited {:?}", output.status.code())
        } else {
            message.to_owned()
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_owned())
}
