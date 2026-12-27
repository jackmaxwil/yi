pub(crate) mod apply;
pub(crate) mod blocks;
pub(crate) mod clipboard;
mod documents;
mod edit;
pub mod format;
pub mod input;
pub mod messages;
pub(crate) mod mismatch;
pub mod normalize;
pub mod parser;
pub(crate) mod patcher;
pub(crate) mod prefixes;
pub(crate) mod read_args;
pub(crate) mod rebase;
pub(crate) mod snapshots;
pub mod tokenizer;
pub mod tool;
pub mod types;
mod values;

/// `text` with the line edits of `patch` made, for a draft the host holds in memory: the header
/// may be left out, and an operation on files is refused, since no file is behind it.
pub fn patch_text(text: &str, patch: &str) -> Result<String, String> {
    let patch = patch.trim_start();
    let whole = match patch.starts_with('[') {
        true => patch.to_owned(),
        false => format!("[draft]\n{patch}"),
    };
    let parsed = input::Patch::parse(&whole, None).map_err(|error| error.to_string())?;
    let [section] = parsed.sections.as_slice() else {
        return Err("a patch of the draft has one section".to_owned());
    };
    let section = section.parse().map_err(|error| error.to_string())?;
    let blocks = (section.edits.iter()).any(|edit| matches!(edit, types::Edit::Block { .. }));
    if blocks || section.file_op.is_some() {
        return Err("the draft takes line edits only, by row number".to_owned());
    }
    let mut clipboard = types::Clipboard::default();
    apply::apply_edits(text, section.edits, &mut clipboard).map(|applied| applied.text)
}

#[cfg(test)]
mod tests {
    use super::patch_text;

    /// Dies with a patch that renames or removes a file, or guesses a block, taken as an edit.
    #[test]
    fn a_draft_takes_line_edits_and_refuses_the_rest() {
        let draft = "na\u{ef}ve one\ntwo\nthree";
        for patch in ["PUT 2.=2:\n+TWO", "[a.md]\nPUT 2.=2:\n+TWO"] {
            assert_eq!(
                patch_text(draft, patch).as_deref(),
                Ok("na\u{ef}ve one\nTWO\nthree")
            );
        }
        for patch in [
            "REM",
            "MV other.md",
            "PUT.BLK 2:\n+x",
            "PUT 9.=9:\n+x",
            "two words",
        ] {
            assert!(patch_text(draft, patch).is_err(), "{patch:?} was taken");
        }
    }
}
