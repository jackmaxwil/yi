//! A runner's output, read by the line as the file it goes to grows.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

/// Bytes held of one line; a longer one is read with its middle left out.
const LINE: usize = 16 << 20;

/// The lines a file grows by, read as they come.
pub(super) struct Tail {
    path: PathBuf,
    file: Option<File>,
    from: u64,
    held: Vec<u8>,
    /// Bytes of `held` handed out already.
    read: usize,
    /// Bytes left out of the line being read.
    gone: usize,
}

/// Whether `text` may be cut at `at`: between two characters, and through no escape of JSON's, so
/// what is left of a line of it still reads.
fn parts(text: &[u8], at: usize) -> bool {
    let slash = |at: usize| text.get(at) == Some(&b'\\');
    // A `\\` is an escape and no start of one.
    let starts = |from: usize| {
        let before = (0..from).rev().take_while(|at| slash(*at)).count();
        slash(from) && before.is_multiple_of(2)
    };
    let ends = |from: usize| match text.get(from.saturating_add(1)) {
        Some(b'u') => from.saturating_add(6),
        _ => from.saturating_add(2),
    };
    let inside = (at.saturating_sub(5)..at).any(|from| starts(from) && ends(from) > at);
    !inside && text.get(at).is_none_or(|byte| byte & 0xC0 != 0x80)
}

impl Tail {
    pub(super) fn new(path: PathBuf, from: u64) -> Self {
        Self {
            path,
            file: None,
            from,
            held: Vec::new(),
            read: 0,
            gone: 0,
        }
    }

    /// The next whole line, with no newline, and the bytes left out of it; reads on when none is
    /// held.
    pub(super) fn line(&mut self) -> Option<(String, usize)> {
        let mut seen = 0_usize;
        loop {
            let left = self.held.get(self.read..).unwrap_or_default();
            let end = left.iter().skip(seen).position(|byte| *byte == b'\n');
            if let Some(end) = end.map(|end| end.saturating_add(seen)) {
                let line = String::from_utf8_lossy(left.get(..end)?).into_owned();
                self.read = self.read.saturating_add(end).saturating_add(1);
                let gone = std::mem::take(&mut self.gone);
                return Some((line.trim_end_matches('\r').to_owned(), gone));
            }
            seen = left.len();
            self.held.drain(..std::mem::take(&mut self.read));
            if seen > LINE {
                self.cut();
                seen = self.held.len();
            }
            if !self.more() {
                return None;
            }
        }
    }

    /// Leaves out the middle of the one line held.
    fn cut(&mut self) {
        let (head, tail) = (LINE / 2, self.held.len().saturating_sub(LINE / 4));
        let whole = |at: &usize| parts(&self.held, *at);
        let ends = (0..=head).rev().find(whole).zip((tail..).find(whole));
        if let Some((head, tail)) = ends {
            self.held.drain(head..tail);
            self.gone = self.gone.saturating_add(tail.saturating_sub(head));
        }
    }

    fn more(&mut self) -> bool {
        if self.file.is_none() {
            self.file = File::open(&self.path).ok();
            let sought = self
                .file
                .as_mut()
                .map(|file| file.seek(SeekFrom::Start(self.from)));
            if !matches!(sought, Some(Ok(_))) {
                self.file = None;
                return false;
            }
        }
        let Some(file) = &self.file else {
            return false;
        };
        let mut chunk = file.take(1 << 20);
        chunk.read_to_end(&mut self.held).is_ok_and(|read| read > 0)
    }

    /// The line being printed, not ended yet.
    pub(super) fn left(&self) -> String {
        String::from_utf8_lossy(self.held.get(self.read..).unwrap_or_default()).into_owned()
    }
}
