pub(crate) fn command_path_arguments(command: &str) -> Vec<String> {
    let mut words = command
        .split_whitespace()
        .skip_while(|word| crate::catastrophic::wraps(word));
    let program = words.next().unwrap_or_default();
    let tail: Vec<&str> = words.collect();
    if program != "sed" && !program.ends_with("/sed") {
        return std::iter::once(program.to_owned())
            .chain(tail.into_iter().map(str::to_owned))
            .collect();
    }
    let mut paths = vec![program.to_owned()];
    let mut index = 0;
    let mut script_seen = false;
    while let Some(word) = tail.get(index).copied() {
        match word {
            "-e" | "--expression" => index = index.saturating_add(2),
            "-f" | "--file" => {
                if let Some(path) = tail.get(index.saturating_add(1)) {
                    paths.push((*path).to_owned());
                }
                index = index.saturating_add(2);
            }
            _ if word.starts_with("--file=") => {
                if let Some(path) = word.strip_prefix("--file=") {
                    paths.push(path.to_owned());
                }
                index = index.saturating_add(1);
            }
            _ if word.starts_with("--expression=") || word.starts_with('-') => {
                index = index.saturating_add(1);
            }
            _ if !script_seen => {
                script_seen = true;
                index = index.saturating_add(1);
            }
            _ => {
                paths.push(word.to_owned());
                index = index.saturating_add(1);
            }
        }
    }
    paths
}
