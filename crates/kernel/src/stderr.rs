const STDERR_KEPT_BYTES: usize = 16_384;
const STDERR_SHOWN_CHARS: usize = 4_096;
/// Python's faulthandler opens every fatal-signal dump with this line.
const FATAL_DUMP_START: &str = "Fatal Python error";

/// The kernel's stderr as Yi keeps it: the last [`STDERR_KEPT_BYTES`], and a count of the rest.
#[derive(Default)]
pub(crate) struct Stderr {
    kept: String,
    dropped_chars: usize,
}

impl Stderr {
    pub(crate) fn push(&mut self, text: &str) {
        self.kept.push_str(text);
        let Some(over) = self.kept.len().checked_sub(STDERR_KEPT_BYTES) else {
            return;
        };
        let boundary = (over..=self.kept.len())
            .find(|index| self.kept.is_char_boundary(*index))
            .unwrap_or(self.kept.len());
        let dropped = self.kept.drain(..boundary).count();
        self.dropped_chars = self.dropped_chars.saturating_add(dropped);
    }

    /// A crash dump is shown from its first line, the frame that died; other stderr by its tail.
    pub(crate) fn shown(&self) -> String {
        let kept = self.kept.as_str();
        let total = kept.chars().count().saturating_add(self.dropped_chars);
        let caps = format!(
            "shown cap {STDERR_SHOWN_CHARS} characters, stored cap {STDERR_KEPT_BYTES} bytes"
        );
        let Some(dump) = kept
            .rfind(FATAL_DUMP_START)
            .and_then(|start| kept.get(start..))
        else {
            let tail: String = kept
                .chars()
                .skip(kept.chars().count().saturating_sub(STDERR_SHOWN_CHARS))
                .collect();
            let shown = tail.chars().count();
            return match total {
                0 => "(empty)".to_owned(),
                _ if shown == total => tail,
                _ => format!(
                    "[… kept the last {shown} of {total} characters of kernel stderr ({caps}); \
                     no call returns the rest]\n{tail}"
                ),
            };
        };
        let dump_chars = dump.chars().count();
        let mut out = match total.saturating_sub(dump_chars) {
            0 => String::new(),
            earlier => format!(
                "[… {earlier} of {total} characters of kernel stderr before the crash dump not \
                 shown (a dump is shown from its first line; {caps}); no call returns them]\n"
            ),
        };
        out.extend(dump.chars().take(STDERR_SHOWN_CHARS));
        if dump_chars > STDERR_SHOWN_CHARS {
            out.push_str(&format!(
                "\n[… kept the first {STDERR_SHOWN_CHARS} of {dump_chars} characters of the crash \
                 dump ({caps}); no call returns the rest]"
            ));
        }
        out
    }
}

#[cfg(test)]
#[path = "../tests/unit/stderr.rs"]
mod tests;
