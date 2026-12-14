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
    let address = path.to_str().and_then(|p| Address::new(Kind::File, p).ok());
    let address = address.ok_or("its path is no address")?;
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
