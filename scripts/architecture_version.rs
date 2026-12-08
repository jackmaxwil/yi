/// The first word after `version:` in docs/ARCHITECTURE.md: the number `yi --version` and the
/// server's `initialize` answer carry. Included by both build scripts and the tests that check them.
fn architecture_version(map: &str) -> Result<&str, &'static str> {
    map.lines()
        .find_map(|line| line.strip_prefix("version:"))
        .and_then(|rest| rest.split_whitespace().next())
        .ok_or("docs/ARCHITECTURE.md has no `version:` line")
}
