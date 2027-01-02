//! The terminal's permission prompt: one question on stderr, one keystroke back.

pub(crate) fn asker(stop: yi_runtime::stop::Stop) -> yi_runtime::Asker {
    std::sync::Arc::new(move |ask: &yi_runtime::PermissionAsk<'_>| tty_ask(ask, &stop))
}

fn tty_ask(
    ask: &yi_runtime::PermissionAsk<'_>,
    stop: &yi_runtime::stop::Stop,
) -> yi_runtime::AskOutcome {
    use std::io::Write;
    eprintln!("\n{}\n{}", ask.title, ask.text());
    for (index, grant) in ask.grants.iter().enumerate() {
        eprintln!("  [a{}] always allow {}", index + 1, grant.label);
    }
    eprint!("Allow? [y]es once / [a]lways (a1) / [N]o: ");
    let _ = std::io::stderr().flush();
    // Invariant: this runs on the runtime's one thread, so a signal is read here or not at all.
    while !yi_runtime::stop::wait_stdin(std::time::Duration::from_millis(100)) {
        if stop.asked().is_some() {
            return yi_runtime::AskOutcome::Reject;
        }
    }
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line).is_err() {
        return yi_runtime::AskOutcome::Reject;
    }
    match line.trim().to_lowercase().as_str() {
        "y" | "yes" => yi_runtime::AskOutcome::AllowOnce,
        "a" | "always" => yi_runtime::AskOutcome::AllowAlways(0),
        other => other
            .strip_prefix('a')
            .and_then(|index| index.parse::<usize>().ok())
            .and_then(|index| index.checked_sub(1))
            .map_or(
                yi_runtime::AskOutcome::Reject,
                yi_runtime::AskOutcome::AllowAlways,
            ),
    }
}

#[cfg(feature = "tui")]
pub(crate) fn eprint_dim(line: &str) {
    use std::io::IsTerminal;
    if std::io::stderr().is_terminal() {
        eprintln!("\x1b[2m{line}\x1b[0m");
    } else {
        eprintln!("{line}");
    }
}
