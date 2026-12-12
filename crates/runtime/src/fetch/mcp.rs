use std::path::Path;

/// Invariant: every MCP socket and token stays in the one-shot CLI, never here.
pub trait McpResourceRead: Send + Sync {
    fn read(&self, server: &str, resource: &str) -> Result<String, String>;

    /// Connects `entry` of `config`, a file no sandbox writes, as `@session` on the host and
    /// returns the connect reply as JSON text (D296).
    fn connect_server(&self, config: &Path, entry: &str, session: &str) -> Result<String, String> {
        let _ = (config, entry, session);
        Err("mcp connect is unavailable in this session".to_owned())
    }

    /// Runs one `yi mcp --json <args>` and returns its stdout. The host owns the
    /// child; this trait only carries the request across the crate boundary.
    fn invoke(&self, args: &[String]) -> Result<String, String> {
        let _ = args;
        Err("mcp is unavailable in this session".to_owned())
    }
}
