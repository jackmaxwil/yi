//! One look at a folder at a time, however many apps and sessions ask at once.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use yi_types::commit::ChangesResult;

type Answer = (ChangesResult, Option<PathBuf>);

#[derive(Default)]
struct Asked {
    /// How many have asked so far.
    count: AtomicU64,
    /// The last look's answer, and how many had asked when it began; kept only while others wait.
    last: Mutex<Option<(u64, Answer)>>,
}

static ASKED: Mutex<BTreeMap<PathBuf, Arc<Asked>>> = Mutex::new(BTreeMap::new());

/// What `look` says of `root`. Whoever asks while one runs waits, and all of them share the next.
/// Invariant: an answer began after it was asked for, so it holds what the asker had just done.
pub(super) fn one_at_a_time(root: &Path, look: impl FnOnce() -> Answer) -> Answer {
    let asked = {
        let mut all = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(all.entry(root.to_path_buf()).or_default())
    };
    let mine = asked.count.fetch_add(1, Ordering::SeqCst);
    let mut last = asked.last.lock().unwrap_or_else(PoisonError::into_inner);
    // This one and the map's: nobody else waits.
    let alone = || Arc::strong_count(&asked) <= 2;
    let shared = last.take().filter(|(began, _)| *began > mine);
    let (began, answer) = shared.unwrap_or_else(|| {
        let began = asked.count.load(Ordering::SeqCst);
        (began, look())
    });
    *last = (!alone()).then(|| (began, answer.clone()));
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc::channel;

    /// Dies when every app reads the folder for itself, or is given a look that began before it
    /// asked.
    #[test]
    fn those_who_ask_while_one_looks_share_the_next_look() -> Result<(), Box<dyn std::error::Error>>
    {
        const LATER: usize = 7;
        let root = Path::new("/share/日本");
        let looks = AtomicUsize::new(0);
        let answer = |id: usize| {
            let answer = ChangesResult {
                id: id.to_string(),
                ..ChangesResult::default()
            };
            (answer, None)
        };
        let (looking, began) = channel();
        let (go, wait) = channel::<()>();
        let ids: Vec<String> = std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                one_at_a_time(root, move || {
                    let _ = looking.send(());
                    let _ = wait.recv();
                    answer(0)
                })
            });
            began.recv()?;
            let ask = || one_at_a_time(root, || answer(looks.fetch_add(1, Ordering::SeqCst) + 1));
            let later: Vec<_> = (0..LATER).map(|_| scope.spawn(ask)).collect();
            let waiting = |all: &BTreeMap<PathBuf, Arc<Asked>>| {
                let asked = all
                    .get(root)
                    .map(|asked| asked.count.load(Ordering::SeqCst));
                asked == u64::try_from(LATER + 1).ok()
            };
            while !waiting(&ASKED.lock().unwrap_or_else(PoisonError::into_inner)) {
                std::thread::yield_now();
            }
            go.send(())?;
            let mut ids = Vec::new();
            for one in std::iter::once(first).chain(later) {
                ids.push(one.join().map_err(|_| "a look panicked")?.0.id);
            }
            Ok::<_, Box<dyn std::error::Error>>(ids)
        })?;
        assert_eq!(ids.first().map(String::as_str), Some("0"));
        assert!(ids.iter().skip(1).all(|id| id == "1"), "{ids:?}");
        assert_eq!(looks.load(Ordering::SeqCst), 1);
        assert_eq!(
            one_at_a_time(root, || answer(9)).0.id,
            "9",
            "nothing is kept"
        );
        Ok(())
    }
}
