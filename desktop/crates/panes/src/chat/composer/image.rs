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
use yd_core::address::attach::{AttachMsg, Inline, MAX_ATTACHED};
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
    kept(win, "pasted", "png", image.png(), label).is_ok()
}

/// Attaches a photo the library handed over, or says why it was not. Invariant: the library's
/// copy is deleted once its handle drops, so the bytes are kept in the app's folder.
pub(super) fn picked(win: &mut Win, handle: &FileHandle) -> Result<(), String> {
    let bytes =
        (handle.read_bytes()).map_err(|error| format!("the photo could not be read: {error}"))?;
    let ext = handle.extension().unwrap_or("jpg");
    kept(win, "picked", ext, &bytes, handle.name().to_owned())
}

/// The image type a model reads for the extension `ext`, which a prompt can carry whole.
fn mime(ext: &str) -> Option<&'static str> {
    match ext.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

/// Keeps `bytes` under the app's folder and attaches them as the file `label`, carried whole
/// when a model reads its type, since a host on another machine cannot open the kept path.
fn kept(win: &mut Win, dir: &str, ext: &str, bytes: &[u8], label: String) -> Result<(), String> {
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
    let thing = Thing {
        label,
        address,
        excerpt: None,
    };
    let change = match mime(ext) {
        Some(mime) => {
            let data = base64::engine::general_purpose::STANDARD.encode(bytes);
            AttachMsg::Inline(
                thing,
                Inline {
                    mime: mime.to_owned(),
                    data,
                },
            )
        }
        None => AttachMsg::Toggle(thing),
    };
    dispatch(win, Msg::Attach(change));
    Ok(())
}
