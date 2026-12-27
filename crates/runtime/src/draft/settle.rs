//! `_yi/settle`: a draft and the file it clashes with, cut into pieces by git's own diff, settled
//! one clash at a time. The merged text is the draft, so every app types into it and saves it.

use std::collections::HashMap;
use std::path::Path;
use std::time::UNIX_EPOCH;

use yi_permission::{CatastrophicContext, ReadGate};
use yi_types::draft::{AcpDraftChanged, MAX_DRAFT, StoredDraft, draft_file, hash};
use yi_types::settle::{
    Held, Hunk, Piece, SettleAsk, SettleResult, Settling, Side, WHOLE, Whole, again, carry,
    compared, left, merged, pick, text_of,
};

use super::{Disk, Found, Slot, bring, changed, lock, look, placed, standing};
use crate::lane::{LaneError, git};

/// The runs of lines `git diff` says differ. Invariant: git reads one number a line, equal lines
/// the same one, so no text, line end or name in a file can be read as part of git's answer.
fn hunks(dir: &Path, old: &str, new: &str) -> Result<Vec<Hunk>, String> {
    let mut known: HashMap<&str, usize> = HashMap::new();
    let mut files = Vec::new();
    for (name, text) in [("old", old), ("new", new)] {
        let mut lines = String::new();
        for line in text.split_inclusive('\n') {
            let next = known.len();
            let number = known.entry(line).or_insert(next);
            lines.push_str(&number.to_string());
            lines.push('\n');
        }
        let at = dir.join(name);
        std::fs::write(&at, lines).map_err(|error| format!("{}: {error}", at.display()))?;
        files.push(at);
    }
    let args = [
        "diff",
        "--no-index",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--text",
        "--inter-hunk-context=0",
        "--no-indent-heuristic",
        "--diff-algorithm=myers",
        "-U0",
        "--",
        "old",
        "new",
    ];
    let answer = git(dir, &args);
    for file in files {
        let _left_for_the_draft_to_take = std::fs::remove_file(file);
    }
    let patch = match answer {
        Ok(_) => return Ok(Vec::new()),
        Err(LaneError::Git {
            exit_code: Some(1),
            output,
            ..
        }) => output,
        Err(error) => return Err(format!("git could not compare the two texts: {error}")),
    };
    let read = |span: &str| -> Option<std::ops::Range<usize>> {
        let (at, count) = span
            .get(1..)?
            .split_once(',')
            .unwrap_or((span.get(1..)?, "1"));
        let (at, count) = (at.parse::<usize>().ok()?, count.parse::<usize>().ok()?);
        // git names an empty run by the line above it.
        let from = if count == 0 { at } else { at.checked_sub(1)? };
        Some(from..from.checked_add(count)?)
    };
    let heads = patch.lines().filter_map(|line| line.strip_prefix("@@ "));
    let hunks = heads.map(|head| {
        let mut spans = head.split(' ');
        let (old, new) = (read(spans.next()?)?, read(spans.next()?)?);
        Some(Hunk { old, new })
    });
    let hunks: Option<Vec<Hunk>> = hunks.collect();
    // Texts that differ with no run of lines that does would be taken as one text.
    let hunks = hunks.filter(|hunks| !hunks.is_empty());
    hunks.ok_or_else(|| format!("git's comparison did not read: {patch}"))
}

fn merge(dir: &Path, was: Option<&str>, yours: &str, theirs: &str) -> Result<Vec<Piece>, String> {
    let Some(was) = was else {
        return Ok(compared(yours, theirs, &hunks(dir, yours, theirs)?));
    };
    let (mine, other) = (hunks(dir, was, yours)?, hunks(dir, was, theirs)?);
    Ok(merged(was, (yours, &mine), (theirs, &other)))
}

/// `pieces` made again with their text as it is now, the answers that still hold kept.
pub(super) fn remerge(dir: &Path, old: &[Piece], theirs: &str) -> Result<Vec<Piece>, String> {
    let mut folded = Vec::new();
    loop {
        let (was, mine) = again(old, &folded);
        let mut new = merge(dir, Some(&was), &mine, theirs)?;
        let lost = carry(old, &mut new, &folded);
        if lost.is_empty() {
            return Ok(new);
        }
        folded.extend(lost);
    }
}

fn returns(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// Makes texts comparable: where one has lines of both ends, those read without their `\r` get it
/// back, so a line is changed only when somebody changed it.
fn level(texts: [&mut (String, bool); 3]) {
    let mixed = |(text, crlf): &(String, bool)| !crlf && text.contains("\r\n");
    if texts.iter().any(|text| mixed(text)) {
        for text in texts {
            if text.1 {
                text.0 = returns(&text.0);
            }
        }
    }
}

/// What a merge starts from: the person's text, what it began from when that is known, and theirs,
/// each with whether its line ends were read off.
pub(super) struct Texts {
    pub mine: (String, bool),
    pub was: Option<(String, bool)>,
    pub theirs: (String, bool),
}

pub(super) fn begin(dir: &Path, texts: Texts) -> Result<Settling, String> {
    let Texts {
        mut mine,
        was,
        mut theirs,
    } = texts;
    let unknown = was.is_none();
    let mut was = was.unwrap_or_default();
    level([&mut mine, &mut was, &mut theirs]);
    let from = (!unknown).then_some(was.0.as_str());
    let pieces = merge(dir, from, &mine.0, &theirs.0)?;
    Ok(Settling {
        pieces,
        crlf: mine.1 && !mine.0.contains('\r'),
        mine: mine.0,
        was: was.0,
        unknown,
        ..Settling::default()
    })
}

/// Theirs as the pieces of `settling` can be compared with it.
fn theirs_for(settling: &mut Settling, disk: &Disk) -> String {
    let raw = settling.mine.contains("\r\n") || text_of(&settling.pieces).contains("\r\n");
    if raw && disk.crlf {
        return returns(&disk.text);
    }
    if !raw && settling.crlf && !disk.crlf && disk.text.contains("\r\n") {
        for text in [&mut settling.mine, &mut settling.was] {
            *text = returns(text);
        }
        for piece in &mut settling.pieces {
            piece.now = returns(&piece.now);
            if let Some(sides) = &mut piece.sides {
                for text in [&mut sides.was, &mut sides.yours, &mut sides.theirs] {
                    *text = returns(text);
                }
            }
        }
        settling.crlf = false;
    }
    disk.text.clone()
}

fn millis(at: &Path) -> Option<u64> {
    let since = std::fs::metadata(at).ok()?.modified().ok()?;
    let since = since.duration_since(UNIX_EPOCH).ok()?;
    u64::try_from(since.as_millis()).ok()
}

/// The text the draft began from, where it is still the text of the file it began from.
fn known(was: &str, base: Option<&str>) -> bool {
    base.is_some_and(|base| hash(was.as_bytes()) == base || hash(returns(was).as_bytes()) == base)
}

/// Brings the draft up to `disk`: a merge begun, taken up, made again, or thrown away first.
/// Returns whether the file had moved under a merge already begun.
fn follow(slot: &Slot, draft: &mut StoredDraft, disk: &Disk, over: bool) -> Result<bool, String> {
    let dir = slot.dir();
    let now = Some(disk.hash.clone());
    let begun = draft.settling.take();
    let mut moved = false;
    let mut settling = match begun {
        Some(settling) if !over && settling.disk == now => settling,
        Some(mut settling) if !over => {
            let theirs = theirs_for(&mut settling, disk);
            settling.pieces = remerge(dir, &settling.pieces, &theirs)?;
            moved = true;
            settling
        }
        begun => {
            let (mine, was, base, crlf, at) = match begun {
                Some(old) => (old.mine, old.was, old.base, old.crlf, old.yours_at),
                None => {
                    let at = millis(&slot.at);
                    let texts = (draft.text.clone(), draft.was.clone());
                    (texts.0, texts.1, draft.base.clone(), draft.crlf, at)
                }
            };
            let was = known(&was, base.as_deref()).then_some((was, crlf));
            let texts = Texts {
                mine: (mine, crlf),
                was,
                theirs: (disk.text.clone(), disk.crlf),
            };
            Settling {
                base,
                yours_at: at,
                ..begin(dir, texts)?
            }
        }
    };
    settling.disk = now;
    draft.settling = Some(settling);
    Ok(moved)
}

/// Puts the pieces into the draft. Invariant: the draft stands on the file as it is now only once
/// no clash is open, so until then every save finds a changed file and writes nothing.
pub(super) fn stand(draft: &mut StoredDraft, disk: Option<&Disk>) -> Result<(), String> {
    let Some(settling) = &mut draft.settling else {
        return Ok(());
    };
    draft.text = text_of(&settling.pieces);
    if draft.text.len() > MAX_DRAFT {
        let (kept, cap) = (draft.text.len(), MAX_DRAFT);
        return Err(format!(
            "the text would be {kept} bytes; one past {cap} bytes (MAX_DRAFT) is not edited"
        ));
    }
    match disk.filter(|_| left(&settling.pieces) == 0) {
        Some(disk) => {
            draft.was = theirs_for(settling, disk);
            let ended = disk.text.contains('\n');
            draft.crlf = if ended { disk.crlf } else { settling.crlf };
            draft.base = Some(disk.hash.clone());
        }
        None => {
            draft.was.clone_from(&settling.was);
            (draft.base, draft.crlf) = (settling.base.clone(), settling.crlf);
        }
    }
    Ok(())
}

fn held(text: Option<&str>) -> Held {
    Held {
        bytes: text.map(|text| text.len() as u64),
        text: text.map(str::to_owned),
    }
}

fn result(path: String, draft: &StoredDraft, slot: &Slot) -> SettleResult {
    let mut result = SettleResult {
        path,
        hash: hash(draft.text.as_bytes()),
        ..SettleResult::default()
    };
    if let Some(settling) = &draft.settling {
        let merging = settling.merging.as_ref();
        result.pieces.clone_from(&settling.pieces);
        result.unknown = settling.unknown;
        result.yours_at = settling.yours_at;
        result.merging = merging.map(|merging| merging.from.clone());
        result.theirs_at = match merging {
            Some(merging) => merging.at,
            None => millis(&slot.file),
        };
    }
    result
}

type Settled = (SettleResult, Option<AcpDraftChanged>);

/// Answers one `_yi/settle` ask about `path` under `root`, with the notice for the other apps
/// when it changed something.
pub fn settle(home: &Path, root: &Path, path: &str, ask: SettleAsk) -> Result<Settled, String> {
    // By the name asked for first: a link that clashes is settled as the link, not what it is to.
    if let Some(whole) = bring::whole(home, root, path, &ask)? {
        return Ok((whole, None));
    }
    let (file, path) = placed(root, path)?;
    if let Some(whole) = bring::whole(home, root, &path, &ask)? {
        return Ok((whole, None));
    }
    let _lock = lock(home)?;
    let at = draft_file(home, &file);
    let slot = Slot { at, file };
    let gate = ReadGate::new(&CatastrophicContext::detect(root));
    let (draft, found) = (slot.load()?, look(&gate, &slot.file)?);
    let nothing = |path: String| SettleResult {
        path,
        ..SettleResult::default()
    };
    let Some(mut draft) = draft else {
        let stale = matches!(ask, SettleAsk::Pick { .. });
        let nothing = SettleResult {
            stale,
            ..nothing(path)
        };
        return Ok((nothing, None));
    };
    let before = draft.clone();
    let of_merge = super::merging(&draft).is_some();
    let disk = match &found {
        Found::Text(disk) => Some(disk),
        Found::Gone | Found::ReadOnly(_) => None,
    };
    let over = matches!(ask, SettleAsk::Start { again: true });
    let mut moved = false;
    if of_merge {
        if let Some(settling) = draft.settling.as_mut().filter(|_| over) {
            bring::again(slot.dir(), settling)?;
        }
    } else if let Some(disk) = disk {
        if draft.settling.is_none() && draft.base.as_ref() == Some(&disk.hash) {
            return Ok((nothing(path), None));
        }
        moved = follow(&slot, &mut draft, disk, over)?;
    } else {
        return whole(&slot, path, draft, &found, ask);
    }
    let stale = match (ask, &mut draft.settling) {
        (
            SettleAsk::Pick {
                id,
                side,
                text,
                saw,
            },
            Some(settling),
        ) => !pick(&mut settling.pieces, &id, side, text, saw.as_deref()),
        _ => false,
    };
    stand(&mut draft, disk.filter(|_| !of_merge))?;
    let answer = SettleResult {
        moved,
        stale,
        ..result(path.clone(), &draft, &slot)
    };
    if draft == before {
        return Ok((answer, None));
    }
    slot.keep(&draft)?;
    let notice = changed(&standing(path, Some(&draft), &found, false));
    Ok((answer, Some(notice)))
}

/// A draft whose file is gone or is no text now: the person's text is kept, or thrown away.
fn whole(
    slot: &Slot,
    path: String,
    mut draft: StoredDraft,
    found: &Found,
    ask: SettleAsk,
) -> Result<Settled, String> {
    let mut answer = None;
    let mut notice = None;
    let mut stale = false;
    if let SettleAsk::Pick { id, side, saw, .. } = ask {
        // The other side takes this text away, so not with words nobody saw as they picked it.
        stale = side == Side::Theirs && saw.is_some_and(|saw| saw != hash(draft.text.as_bytes()));
        let side = Some(side).filter(|_| id == WHOLE);
        match (&side, found) {
            _ if stale => {}
            (Some(Side::Yours), Found::ReadOnly(why)) => return Err(why.clone()),
            (Some(Side::Yours), _) => {
                (draft.base, draft.settling) = (None, None);
                draft.was.clear();
                slot.keep(&draft)?;
                notice = Some(standing(path.clone(), Some(&draft), found, false));
            }
            (Some(Side::Theirs), _) => {
                slot.drop_draft()?;
                notice = Some(standing(path.clone(), None, found, false));
            }
            _ => {
                let stale = SettleResult {
                    stale: true,
                    ..result(path, &draft, slot)
                };
                return Ok((stale, None));
            }
        }
        answer = side.filter(|_| !stale);
    }
    let whole = Whole {
        yours: held(Some(&draft.text)),
        theirs: match found {
            Found::ReadOnly(_) => Held {
                bytes: std::fs::metadata(&slot.file).ok().map(|meta| meta.len()),
                text: None,
            },
            _ => held(None),
        },
        answer,
    };
    let result = SettleResult {
        whole: Some(whole),
        pieces: Vec::new(),
        stale,
        ..result(path, &draft, slot)
    };
    Ok((result, notice.as_ref().map(changed)))
}
