use super::{SEPARATORS, wraps};

/// Whether a command, or a cell's Python, has macOS's keychain tool give up what Yi keeps.
// ponytail: by the text; a script file, a name built as it runs or another program passes.
pub fn command_reads_kept(text: &str) -> bool {
    let splits = |c: char| SEPARATORS.contains(&c) || "'\"\\{}[]<>,!".contains(c);
    let runs = text.split(splits).any(|part| {
        let program = part.split_whitespace().find(|word| !wraps(word));
        program.is_some_and(|word| word.rsplit('/').next() == Some("security"))
    });
    let plain = text.replace(['\'', '"', '\\'], "");
    // With no account, service or label but Yi's, the tool gives the first item there is.
    let unnamed = |tail: &str| {
        let words = tail.split(SEPARATORS).next().unwrap_or_default();
        let words = words.split(|c: char| c.is_whitespace() || ",[]".contains(c));
        let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
        !words.windows(2).any(|pair| {
            matches!(pair, [flag, value] if flag.starts_with('-') && flag.ends_with(['a', 's', 'l']) && *value != "yi")
        })
    };
    let mut finds = plain.split("find-generic-password").skip(1);
    let kept = ["yi.secret.", "yi-mcp", "dump-keychain"];
    runs && (kept.iter().any(|name| plain.contains(name)) || finds.any(unnamed))
}
