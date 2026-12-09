/// Invariant: a paste reaches the model as typed, tabs and escapes included, so only line
/// endings change here; the box draws the rest through [`crate::transcript::show_controls`].
pub fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}
