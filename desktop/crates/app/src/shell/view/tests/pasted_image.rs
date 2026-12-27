//! An image pasted into a chat's composer is attached to the next prompt, as Ctrl-V attaches
//! one in the terminal.

use rune::{ClipboardContent, ClipboardImage};
use yd_panes::settings::pane::file::Disk;

use super::*;

/// A PNG the screen tests decode: 40 by 30, written by a real encoder.
const PNG: &[u8] = include_bytes!("../../../../../ui/src/screen/surface/quad.png");

#[test]
fn a_pasted_image_is_kept_in_the_apps_folder_and_attached() -> Check {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/paste-image");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder)?;
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    if let Some(disk) = runtime
        .state
        .hub
        .try_borrow_mut()?
        .panes
        .get_mut::<Disk>(None)
    {
        *disk = Disk::at(folder.join("settings.json"));
    }
    tap(&mut runtime, "chat-8.composer.input")?;
    let image = ClipboardImage::from_png(PNG.to_vec()).ok_or("not a PNG")?;
    runtime.paste_content(ClipboardContent::new("quad.png").with_image(image));
    rest(&mut runtime);
    let field = by_key(&runtime.elements(), "chat-8.composer.input").and_then(|e| e.text.clone());
    assert_eq!(
        field.as_deref(),
        Some(""),
        "the image's name is not pasted as words"
    );
    let hub = runtime.state.hub.try_borrow()?;
    let [thing] = hub.model.attached.things.as_slice() else {
        return Err(format!("one thing attached, not {:?}", hub.model.attached.things).into());
    };
    assert_eq!(thing.label, "Pasted image 40×30");
    assert_eq!(thing.kind(), Kind::File);
    let kept = std::fs::read(thing.address.id())?;
    assert_eq!(kept, PNG, "the file holds the pasted PNG");
    assert!(
        thing
            .address
            .id()
            .starts_with(folder.join("pasted").to_str().ok_or("path")?)
    );
    Ok(())
}
