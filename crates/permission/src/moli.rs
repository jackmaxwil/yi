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
        .any(|w| MOLI_RISKY.contains(&w.split('=').next().unwrap_or(w)) || w.starts_with("-P"));
    let mut hosts = (words.windows(2))
        .filter(|pair| pair.first() == Some(&"--host"))
        .filter_map(|pair| pair.get(1).copied())
        .chain(words.iter().filter_map(|w| w.strip_prefix("--host=")));
    let exposed = hosts.any(|host| !matches!(host, "127.0.0.1" | "localhost" | "::1"));
    match words.first() {
        Some(&"import") => Class::Destructive,
        _ if risky || exposed => Class::Destructive,
        _ => Class::Unknown,
    }
}
