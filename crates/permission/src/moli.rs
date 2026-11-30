//! How a `moli` command is judged: the page engine's CLI, run by the model in bash.

use crate::safety::Class;

/// Moli flags that weaken a page's guards, carry the user's credentials, or write where the
/// model says; `import` reads a real browser's logins.
const MOLI_RISKY: [&str; 9] = [
    "--disable-web-security",
    "--insecure-disable-tls-host-verification",
    "--client-cert",
    "--client-key",
    "--cookie-jar",
    "--profile-dir",
    "-P",
    "--web-bot-auth-key-file",
    "--remote-allow-origins",
];

/// `moli --version` and `--help` read nothing; a fetch reaches the network as `curl` does; a
/// risky flag, `import`, or a server bound off loopback is destructive.
pub(crate) fn class(argv: &[String]) -> Class {
    let words: Vec<&str> = argv.iter().skip(1).map(String::as_str).collect();
    if words
        .iter()
        .all(|w| matches!(*w, "-V" | "--version" | "-h" | "--help"))
    {
        return Class::Safe;
    }
    let risky = words
        .iter()
        .any(|w| MOLI_RISKY.contains(&w.split('=').next().unwrap_or(w)));
    let host = words
        .iter()
        .position(|w| *w == "--host")
        .and_then(|at| words.get(at.saturating_add(1)))
        .copied()
        .or_else(|| words.iter().find_map(|w| w.strip_prefix("--host=")));
    let exposed = host.is_some_and(|host| !matches!(host, "127.0.0.1" | "localhost" | "::1"));
    match words.first() {
        Some(&"import") => Class::Destructive,
        _ if risky || exposed => Class::Destructive,
        Some(&"fetch" | &"serve") => Class::Unknown,
        _ => Class::Unknown,
    }
}
