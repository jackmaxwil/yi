//! An image pasted into the box, or picked from the photo library, becomes an attachment, as
//! Ctrl-V does in the terminal: it is kept in the app's folder and attached like a chosen file.

use std::collections::hash_map::RandomState;
use std::fs::OpenOptions;
use std::hash::{BuildHasher, Hasher};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use rune::{ClipboardImage, FileHandle};
use yd_core::address::attach::AttachMsg;
use yd_core::address::thing::Thing;
use yd_core::address::uri::Address;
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

/// Attaches a pasted image; false when the paste holds none, so its text pastes as usual.
pub(super) fn take(win: &mut Win, image: Option<&ClipboardImage>) -> bool {
    let Some(image) = image else {
        return false;
    };
    let (width, height) = image.size();
    let label = format!("Pasted image {width}×{height}");
    kept(win, "pasted", "png", image.png(), label)
}

/// Attaches a photo the library handed over. Invariant: the library's copy is deleted once its
/// handle drops, so the bytes are kept in the app's folder as a pasted image's are.
pub(super) fn picked(win: &mut Win, handle: &FileHandle) -> bool {
    let Ok(bytes) = handle.read_bytes() else {
        return false;
    };
    let ext = handle.extension().unwrap_or("jpg");
    kept(win, "picked", ext, &bytes, handle.name().to_owned())
}

/// Keeps `bytes` under the app's folder and attaches them as the file `label`.
fn kept(win: &mut Win, dir: &str, ext: &str, bytes: &[u8], label: String) -> bool {
    let folder = {
        let Ok(hub) = win.hub.try_borrow() else {
            return false;
        };
        if hub.model.attached.is_full() {
            return false;
        }
        hub.panes.get::<Disk>(None).and_then(Disk::folder)
    };
    // With no folder of the app's (a scene), there is nowhere the server could read it from.
    let Some(path) = folder.and_then(|folder| keep(&folder, dir, ext, bytes).ok()) else {
        return false;
    };
    let Some(address) = path.to_str().and_then(|p| Address::new(Kind::File, p).ok()) else {
        return false;
    };
    let thing = Thing {
        label,
        address,
        excerpt: None,
    };
    dispatch(win, Msg::Attach(AttachMsg::Toggle(thing)));
    true
}
