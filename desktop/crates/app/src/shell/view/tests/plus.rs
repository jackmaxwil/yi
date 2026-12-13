//! The phone composer at an iPhone 17 Pro's 402 points: a plus button whose menu attaches,
//! picks the permission mode and the view, beside a model chip short enough to leave room.

use rune::FileHandle;
use yd_panes::chat::pane::{Chat, View};
use yd_panes::settings::pane::file::Disk;

use super::phone::phone_in;
use super::*;

const SIZE: (f32, f32) = (402.0, 874.0);
const SCENE: &str = "shell/narrow-composer";
const PLUS: &str = "chat-8.composer.plus";
const MODEL: &str = "chat-8.composer.model";
const SEND: &str = "chat-8.composer.send";
/// A JPEG a real encoder wrote, standing in for the library's compatible copy of a photo.
const JPEG: &[u8] =
    include_bytes!("../../../../../../../crates/runtime/tests/fixtures/documents/wide-8000.jpg");
/// A turn that thinks and then calls tools, and one that calls tools: `yi serve` on the faux model.
const THINKS: &str = include_str!("../../../../../../fixtures/wire/plan-steps.jsonl");
const CALLS: &str = include_str!("../../../../../../fixtures/wire/tools-turn.jsonl");

fn composer() -> Result<Runtime<Win>, Box<dyn Error>> {
    let mut runtime = unframed_at(SCENE, SIZE)?;
    rest(&mut runtime);
    Ok(runtime)
}

fn rect(runtime: &Runtime<Win>, key: &str) -> Result<[f32; 4], Box<dyn Error>> {
    let shown = runtime.elements();
    let found = by_key(&shown, key).ok_or_else(|| format!("no element {key}"))?;
    Ok(found.rect)
}

/// Opens the plus menu in `pane`'s composer and picks `id` from it.
fn pick(runtime: &mut Runtime<Win>, pane: &str, id: &str) -> Check {
    tap(runtime, &format!("{pane}.composer.plus"))?;
    let menu = runtime.popup_menu().ok_or("the plus opened no menu")?;
    menu.find(id)
        .ok_or_else(|| format!("the menu has no {id}"))?;
    runtime.resolve_popup(Some(id))?;
    rest(runtime);
    Ok(())
}

#[test]
fn the_row_holds_the_plus_and_a_short_model_chip_drawn_whole_before_send() -> Check {
    let runtime = composer()?;
    let shown = runtime.elements();
    assert!(
        by_key(&shown, "chat-8.composer.mode").is_none(),
        "the mode is in the plus menu, not a chip"
    );
    let ([px, _, pw, _], [mx, _, mw, _], [sx, ..]) = (
        rect(&runtime, PLUS)?,
        rect(&runtime, MODEL)?,
        rect(&runtime, SEND)?,
    );
    assert!(px + pw <= mx && mx + mw < sx, "plus, the model, then send");
    // Invariant: a chip squeezed to fit is narrower than in a window with room to spare.
    let mut wide = unframed_at(SCENE, (900.0, SIZE.1))?;
    rest(&mut wide);
    let room = rect(&wide, MODEL)?[2];
    assert!(
        (mw - room).abs() < 0.5,
        "the chip is cut to {mw} of its {room} points"
    );
    assert_eq!(row_text(&shown, MODEL)?, "DeepSeek V4.1 Flash min");
    Ok(())
}

#[test]
fn the_plus_menu_offers_attach_the_modes_and_the_views_and_a_pick_sets_the_mode() -> Check {
    let mut runtime = composer()?;
    let lines = sent(&runtime)?;
    tap(&mut runtime, PLUS)?;
    let menu = runtime.popup_menu().ok_or("the plus opened no menu")?;
    for id in [
        "attach.image",
        "attach.file",
        "mode=ask",
        "mode=auto",
        "view=reasoning",
    ] {
        assert!(menu.find(id).is_some_and(|item| !item.is_checked()), "{id}");
    }
    for id in ["mode=yolo", "view=compact"] {
        assert!(
            menu.find(id).is_some_and(|item| item.is_checked()),
            "{id} is the one picked"
        );
    }
    runtime.resolve_popup(Some("mode=ask"))?;
    rest(&mut runtime);
    let sets: Vec<String> = (lines.borrow().iter())
        .filter(|line| line.contains("set_config_option"))
        .cloned()
        .collect();
    let [set] = sets.as_slice() else {
        return Err(format!("one option set, not {sets:?}").into());
    };
    assert!(set.contains("\"mode\"") && set.contains("\"ask\""), "{set}");
    Ok(())
}

#[test]
fn attach_image_keeps_the_photo_picked_in_the_apps_folder_and_attaches_it() -> Check {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/plus-image");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder)?;
    let mut runtime = composer()?;
    if let Some(disk) = runtime
        .state
        .hub
        .try_borrow_mut()?
        .panes
        .get_mut::<Disk>(None)
    {
        *disk = Disk::at(folder.join("settings.json"));
    }
    pick(&mut runtime, "chat-8", "attach.image")?;
    assert!(runtime.file_dialog().is_some(), "the photo library opens");
    let photo = FileHandle::from_bytes("IMG_0042.jpeg", JPEG.to_vec());
    runtime.resolve_file_dialog_handles(Some(vec![photo]))?;
    rest(&mut runtime);
    let hub = runtime.state.hub.try_borrow()?;
    let [thing] = hub.model.attached.things.as_slice() else {
        return Err(format!("one thing attached, not {:?}", hub.model.attached.things).into());
    };
    assert_eq!(
        (thing.label.as_str(), thing.kind()),
        ("IMG_0042.jpeg", Kind::File)
    );
    let path = std::path::Path::new(thing.address.id());
    assert!(path.starts_with(folder.join("picked")), "{path:?}");
    assert_eq!(path.extension().and_then(|e| e.to_str()), Some("jpeg"));
    assert_eq!(std::fs::read(path)?, JPEG, "the kept file holds the photo");
    Ok(())
}

/// The composer's pane key, and the keys of the conversation's thoughts and steps drawn open.
fn opened(runtime: &Runtime<Win>) -> Result<(String, Vec<String>), Box<dyn Error>> {
    let shown = runtime.elements();
    let plus = keys(&shown)
        .into_iter()
        .find(|k| k.ends_with(".composer.plus"));
    let pane = plus
        .and_then(|k| k.strip_suffix(".composer.plus"))
        .ok_or("no plus")?;
    let open = keys(&shown).into_iter().filter(|k| {
        let thought = k.contains(".thought.") && k.ends_with(".whole");
        thought || (k.contains(".step.") && k.ends_with(".body"))
    });
    Ok((pane.to_owned(), open.map(str::to_owned).collect()))
}

fn view(runtime: &Runtime<Win>, pane: &str) -> Result<View, Box<dyn Error>> {
    let id = pane.strip_prefix("chat-").ok_or("a chat pane")?.parse()?;
    let hub = runtime.state.hub.try_borrow()?;
    let chat = hub.panes.get::<Chat>(Some(yd_core::ids::PaneId(id)));
    Ok(chat.ok_or("no chat state")?.view)
}

#[test]
fn reasoning_opens_the_thoughts_and_compact_folds_them_again() -> Check {
    let mut runtime = phone_in(THINKS, usize::MAX, SIZE)?;
    let (pane, open) = opened(&runtime)?;
    assert_eq!(open, Vec::<String>::new(), "compact opens nothing");
    pick(&mut runtime, &pane, "view=reasoning")?;
    assert_eq!(view(&runtime, &pane)?, View::Reasoning);
    let (_, open) = opened(&runtime)?;
    assert!(!open.is_empty(), "the turn's thoughts are drawn whole");
    assert!(
        open.iter().all(|k| k.ends_with(".whole")),
        "and no step: {open:?}"
    );
    pick(&mut runtime, &pane, "view=compact")?;
    assert_eq!(opened(&runtime)?.1, Vec::<String>::new());
    Ok(())
}

#[test]
fn verbose_opens_every_step_and_a_press_still_folds_one() -> Check {
    let mut runtime = phone_in(CALLS, usize::MAX, SIZE)?;
    let (pane, _) = opened(&runtime)?;
    pick(&mut runtime, &pane, "view=verbose")?;
    let (_, open) = opened(&runtime)?;
    let steps: Vec<&String> = open.iter().filter(|k| k.ends_with(".body")).collect();
    // The newest, which the pane following its tail keeps on screen to be pressed.
    let last = steps.last().ok_or("verbose opened no step")?;
    let row = last
        .strip_suffix(".body")
        .ok_or("a step's body")?
        .to_owned();
    let before = steps.len();
    // The verb, since the row's middle names a file, whose press opens the file instead.
    tap(&mut runtime, &format!("{row}.verb"))?;
    let (_, open) = opened(&runtime)?;
    let after = open.iter().filter(|k| k.ends_with(".body")).count();
    assert_eq!(
        after + 1,
        before,
        "the pressed step folds; {row} still open: {open:?}"
    );
    Ok(())
}
