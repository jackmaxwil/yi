//! An image pasted into the box, or picked from the photo library, becomes an attachment, as
//! Ctrl-V does in the terminal: kept in the app's folder, and its bytes sent with the prompt.

use std::collections::hash_map::RandomState;
use std::fs::OpenOptions;
use std::hash::{BuildHasher, Hasher};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use base64::Engine;
use rune::{ClipboardImage, FileHandle};
use yd_core::address::attach::{AttachMsg, MAX_ATTACHED};
use yd_core::address::thing::{Inline, Thing};
use yd_core::address::uri::Address;
use yd_core::ids::ThreadId;
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_ui::win::{Win, dispatch};

use crate::settings::pane::file::Disk;

/// Incident: the terminal's fixed draft name was written through a planted link; a new
/// `<dir>/<salt>.<ext>` under `folder`, readable by this user alone, cannot be.
pub(super) fn keep(folder: &Path, dir: &str, ext: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let dir = folder.join(dir);
    std::fs::create_dir_all(&dir)?;
    let salt = RandomState::new().build_hasher().finish();
    let path = dir.join(format!("{salt:016x}.{ext}"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    file.write_all(bytes)?;
    Ok(path)
}

/// The pictures of this run still in the box, and how many threads were known to be deleted at the
/// last look; none before the first.
#[derive(Default)]
struct Pictures {
    boxed: Vec<PathBuf>,
    gone: Option<usize>,
}

/// The folders a picture is kept in, under the app's own.
const KEPT_IN: [&str; 2] = ["pasted", "picked"];
/// What the file beside a picture says once it was sent, until its thread is known.
const SENT: &str = "sent";

/// The file beside a picture that names each thread it was sent in: empty until it is sent.
fn owner(picture: &Path) -> PathBuf {
    let mut name = picture.as_os_str().to_owned();
    name.push(".thread");
    PathBuf::from(name)
}

fn said(picture: &Path) -> std::io::Result<String> {
    std::fs::read_to_string(owner(picture))
}

/// Adds `thread` to those the picture was sent in; an older app's picture, with no file, stays so.
fn note(picture: &Path, thread: &ThreadId) {
    let Ok(said) = said(picture) else { return };
    let others = (said.lines()).filter(|line| *line != SENT && *line != thread.as_str());
    let all: Vec<&str> = others.chain([thread.as_str()]).collect();
    std::fs::write(owner(picture), all.join("\n")).ok();
}

/// Deletes the pictures nobody can send or see again: taken off, left unsent by an earlier run, or
/// of deleted threads alone. One with no file beside it is an older app's: no one knows whose.
pub(crate) fn sweep(win: &mut Win) {
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    let dropped = std::mem::take(&mut hub.model.attached.dropped);
    let sent = std::mem::take(&mut hub.model.wire.sent);
    let gone = hub.model.wire.gone.len();
    let Some(pictures) = hub.panes.get_mut::<Pictures>(None) else {
        return;
    };
    let first = pictures.gone.is_none();
    let looks = pictures.gone != Some(gone);
    if !looks && sent.is_empty() && pictures.boxed.is_empty() {
        return;
    }
    let boxed = std::mem::take(&mut pictures.boxed);
    let Some(folder) = hub.panes.get::<Disk>(None).and_then(Disk::folder) else {
        return;
    };
    let dirs = KEPT_IN.map(|dir| folder.join(dir));
    for (address, thread) in &sent {
        let path = Path::new(address.id());
        if dirs.iter().any(|dir| path.starts_with(dir)) {
            note(path, thread);
        }
    }
    let delete = |picture: &Path| {
        std::fs::remove_file(picture).ok();
        std::fs::remove_file(owner(picture)).ok();
    };
    let is = |address: &Address, path: &Path| Path::new(address.id()) == path;
    let things = &hub.model.attached.things;
    let (boxed, left): (Vec<_>, Vec<_>) =
        (boxed.into_iter()).partition(|path| things.iter().any(|thing| is(&thing.address, path)));
    for path in left {
        if said(&path).is_ok_and(|said| said.is_empty()) {
            match dropped.iter().any(|address| is(address, &path)) {
                true => delete(&path),
                false => drop(std::fs::write(owner(&path), SENT)),
            }
        }
    }
    if looks {
        let files = dirs.iter().flat_map(std::fs::read_dir).flatten();
        for path in files.flatten().map(|entry| entry.path()) {
            let Ok(said) = said(&path) else { continue };
            let over = |id: &str| hub.model.wire.gone.contains(&ThreadId::new(id));
            let unseen = match said.is_empty() {
                true => first && !boxed.contains(&path),
                false => said.lines().all(over),
            };
            if unseen {
                delete(&path);
            }
        }
    }
    if let Some(pictures) = hub.panes.get_mut::<Pictures>(None) {
        (pictures.boxed, pictures.gone) = (boxed, Some(gone));
    }
}

/// Attaches a pasted image; false when the paste holds none, so its text pastes as usual.
pub(super) fn take(win: &mut Win, image: Option<&ClipboardImage>) -> bool {
    let Some(image) = image else {
        return false;
    };
    let (width, height) = image.size();
    let label = format!("Pasted image {width}×{height}");
    kept(win, "pasted", "png", image.png(), label).is_ok()
}

/// Attaches a photo the library handed over, and the line over the box saying what became of
/// it, if not sent whole. Invariant: the library deletes its copy once the handle drops.
pub(super) fn picked(win: &mut Win, handle: &FileHandle) -> Option<String> {
    let bytes = match handle.read_bytes() {
        Ok(bytes) => bytes,
        Err(error) => {
            return Some(format!(
                "Not attached: the photo could not be read: {error}"
            ));
        }
    };
    let ext = handle.extension().unwrap_or("jpg");
    match kept(win, "picked", ext, &bytes, handle.name().to_owned()) {
        Err(why) => Some(format!("Not attached: {why}")),
        Ok(Some(defect)) => Some(format!(
            "Sent as a link to its file, which only a host on this machine can open: the image {defect}"
        )),
        Ok(None) => None,
    }
}

/// Keeps `bytes` under the app's folder and attaches them as the file `label`, carried whole
/// since a host on another machine cannot open the kept path; the server's refusal, if not.
fn kept(
    win: &mut Win,
    dir: &str,
    ext: &str,
    bytes: &[u8],
    label: String,
) -> Result<Option<String>, String> {
    let folder = {
        let hub = win
            .hub
            .try_borrow()
            .map_err(|_| "the app is busy".to_owned())?;
        if hub.model.attached.is_full() {
            return Err(format!("{MAX_ATTACHED} things are attached already"));
        }
        hub.panes.get::<Disk>(None).and_then(Disk::folder)
    };
    // With no folder of the app's (a scene), there is nowhere the server could read it from.
    let folder = folder.ok_or("the app has no folder to keep it in")?;
    let path =
        keep(&folder, dir, ext, bytes).map_err(|error| format!("it could not be kept: {error}"))?;
    std::fs::write(owner(&path), "").ok();
    let address = path.to_str().and_then(|p| Address::new(Kind::File, p).ok());
    let address = address.ok_or("its path is no address")?;
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(pictures) = hub.panes.get_mut::<Pictures>(None)
    {
        pictures.boxed.push(path);
    }
    // The server's own check judges the type: `jpg` is the one extension that is not its name.
    let ext = ext.to_ascii_lowercase();
    let mime = format!("image/{}", if ext == "jpg" { "jpeg" } else { &ext });
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    let (image, defect) = match Inline::new(&mime, data) {
        Ok(image) => (Some(image), None),
        Err(defect) => (None, Some(defect.to_string())),
    };
    let thing = Thing {
        label,
        address,
        excerpt: None,
        image,
    };
    dispatch(win, Msg::Attach(AttachMsg::Toggle(thing)));
    Ok(defect)
}
