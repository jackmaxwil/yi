//! An image pasted into the box becomes an attachment, as Ctrl-V does in the terminal: its PNG
//! is kept in the app's folder and attached like a file the chooser picked.

use std::collections::hash_map::RandomState;
use std::fs::OpenOptions;
use std::hash::{BuildHasher, Hasher};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use rune::ClipboardImage;
use yd_core::address::attach::AttachMsg;
use yd_core::address::thing::Thing;
use yd_core::address::uri::Address;
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_ui::win::{Win, dispatch};

use crate::settings::pane::file::Disk;

/// Writes `png` to a new file under `folder`/pasted, readable by this user alone.
/// Incident: a fixed name in a shared folder was written through a planted link (the
/// terminal's draft file); the name carries a random salt and the file is made new.
fn keep(folder: &Path, png: &[u8]) -> std::io::Result<PathBuf> {
    let dir = folder.join("pasted");
    std::fs::create_dir_all(&dir)?;
    let salt = RandomState::new().build_hasher().finish();
    let path = dir.join(format!("image-{salt:016x}.png"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    file.write_all(png)?;
    Ok(path)
}

/// Attaches a pasted image; false when the paste holds none, so its text pastes as usual.
pub(super) fn take(win: &mut Win, image: Option<&ClipboardImage>) -> bool {
    let Some(image) = image else {
        return false;
    };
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
    let Some(path) = folder.and_then(|folder| keep(&folder, image.png()).ok()) else {
        return false;
    };
    let Some(address) = path.to_str().and_then(|p| Address::new(Kind::File, p).ok()) else {
        return false;
    };
    let (width, height) = image.size();
    let thing = Thing {
        label: format!("Pasted image {width}×{height}"),
        address,
        excerpt: None,
    };
    dispatch(win, Msg::Attach(AttachMsg::Toggle(thing)));
    true
}
