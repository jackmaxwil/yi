//! An image pasted into a chat's composer is attached to the next prompt, as Ctrl-V attaches
//! one in the terminal.

use rune::{ClipboardContent, ClipboardImage};
use yd_core::address::attach::AttachMsg;
use yd_core::command::table::Route;
use yd_core::ids::ThreadId;
use yd_core::msg::Msg;
use yd_core::reduce::step::commands::PROMPT;
use yd_panes::settings::pane::file::Disk;
use yd_ui::win::dispatch;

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

/// Dies with every picture ever pasted kept for good, or with one a thread still shows gone.
#[test]
fn a_pasted_picture_goes_when_taken_off_or_with_its_thread_and_not_before() -> Check {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/paste-gone");
    let _ = std::fs::remove_dir_all(&folder);
    let pasted = folder.join("pasted");
    std::fs::create_dir_all(&pasted)?;
    // What an earlier run left unsent, and a picture of an app too old to say whose it was.
    for (name, said) in [("unsent.png", Some("")), ("old.png", None)] {
        std::fs::write(pasted.join(name), PNG)?;
        if let Some(said) = said {
            std::fs::write(pasted.join(format!("{name}.thread")), said)?;
        }
    }
    let pictures = || -> Result<Vec<String>, std::io::Error> {
        let files = std::fs::read_dir(&pasted)?.flatten();
        let mut names: Vec<_> = files
            .filter_map(|file| file.file_name().into_string().ok())
            .filter(|name| name.ends_with(".png"))
            .collect();
        names.sort();
        Ok(names)
    };
    let mut runtime = runtime("shell/everything")?;
    if let Some(disk) = (runtime.state.hub.try_borrow_mut()?)
        .panes
        .get_mut::<Disk>(None)
    {
        *disk = Disk::at(folder.join("settings.json"));
    }
    rest(&mut runtime);
    let paste = |runtime: &mut Runtime<Win>| -> Result<String, Box<dyn Error>> {
        tap(runtime, "chat-8.composer.input")?;
        let image = ClipboardImage::from_png(PNG.to_vec()).ok_or("not a PNG")?;
        runtime.paste_content(ClipboardContent::new("quad.png").with_image(image));
        rest(runtime);
        let hub = runtime.state.hub.try_borrow()?;
        let thing = hub.model.attached.things.last().ok_or("nothing attached")?;
        Ok(thing.address.id().to_owned())
    };
    assert_eq!(pictures()?, ["old.png"], "an unsent one was left");
    let first = paste(&mut runtime)?;
    assert!(std::path::Path::new(&first).exists());
    let shown = runtime.elements();
    let chip = shown.iter().filter_map(|e| e.key.clone());
    let chip = (chip.into_iter().find(|key| key.ends_with(".remove"))).ok_or("no chip")?;
    tap(&mut runtime, &chip)?;
    rest(&mut runtime);
    assert_eq!(pictures()?, ["old.png"], "one taken off was kept");

    let sent = paste(&mut runtime)?;
    let thread = {
        let hub = runtime.state.hub.try_borrow()?;
        let thread = yd_ui::shown::thread(&hub, root::MAIN).ok_or("no thread")?;
        thread.id.clone()
    };
    // Sent whole, as Send does: no message names the file.
    let here = Address::new(Kind::Thread, thread.as_str())?;
    let mut run = Run::new(PROMPT).on(Target::Thing(here));
    run.text = Some("look".to_owned());
    runtime.update(|win, _| {
        dispatch(win, Msg::Command(Route::Wire, run));
        dispatch(win, Msg::Attach(AttachMsg::Clear));
    });
    rest(&mut runtime);
    let go = |runtime: &mut Runtime<Win>, thread: &ThreadId| -> Check {
        let mut hub = runtime.state.hub.try_borrow_mut()?;
        hub.model.wire.gone.insert(thread.clone());
        drop(hub);
        rest(runtime);
        Ok(())
    };
    go(&mut runtime, &ThreadId::new("another"))?;
    assert!(std::path::Path::new(&sent).exists(), "a sent one went");
    go(&mut runtime, &thread)?;
    assert_eq!(pictures()?, ["old.png"], "its thread is deleted");
    Ok(())
}
