//! The phone composer at an iPhone 17 Pro's 402 points: a plus button whose menu attaches,
//! picks the permission mode, the model, the improve length and the view, beside the box.

use rune::FileHandle;
use yd_panes::chat::pane::View;
use yd_panes::settings::pane::file::Disk;

use super::phone::phone_in;
use super::*;

const SIZE: (f32, f32) = (402.0, 874.0);
const SCENE: &str = "shell/narrow-composer";
const PLUS: &str = "chat-8.composer.plus";
const MODEL: &str = "chat-8.composer.model";
const INPUT: &str = "chat-8.composer.input";
const SEND: &str = "chat-8.composer.send";
/// A JPEG a real encoder wrote, standing in for the library's compatible copy of a photo.
const JPEG: &[u8] =
    include_bytes!("../../../../../../../crates/runtime/tests/fixtures/documents/wide-8000.jpg");
/// A PNG a real encoder wrote: under a `.jpeg` name, bytes that do not open as their type.
const PNG: &[u8] = include_bytes!("../../../../../ui/src/screen/surface/quad.png");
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

/// Opens the plus menu in `pane`'s composer and picks `id` from it, through its setting's own
/// list when it has one (`view=reasoning` under `go.view`).
fn pick(runtime: &mut Runtime<Win>, pane: &str, id: &str) -> Check {
    tap(runtime, &format!("{pane}.composer.plus"))?;
    if let Some((which, _)) = id.split_once('=') {
        runtime.resolve_popup(Some(&format!("go.{which}")))?;
        rest(runtime);
    }
    let menu = runtime.popup_menu().ok_or("the plus opened no menu")?;
    menu.find(id)
        .ok_or_else(|| format!("the menu has no {id}"))?;
    runtime.resolve_popup(Some(id))?;
    rest(runtime);
    Ok(())
}

/// Dies with the model chip between the box and Send: the owner asked for the plus, the box and
/// Send alone on a phone's row, and the model named, short, in the plus menu.
#[test]
fn the_row_holds_the_plus_the_box_and_send_and_the_menu_names_the_model() -> Check {
    let mut runtime = composer()?;
    let shown = runtime.elements();
    assert!(
        by_key(&shown, MODEL).is_none(),
        "the model is in the plus menu, not a chip"
    );
    let ([px, _, pw, _], [ix, _, iw, _], [sx, ..]) = (
        rect(&runtime, PLUS)?,
        rect(&runtime, INPUT)?,
        rect(&runtime, SEND)?,
    );
    assert!(px + pw <= ix && ix + iw <= sx, "plus, the box, then send");
    tap(&mut runtime, PLUS)?;
    let menu = runtime.popup_menu().ok_or("the plus opened no menu")?;
    let model = menu
        .find("picker.model")
        .map(|item| item.title().to_owned());
    assert_eq!(
        model.as_deref(),
        Some("Model · DeepSeek V4.1 Flash · minimal ›")
    );
    Ok(())
}

/// Dies with a phone's plus menu listing every mode and view: each setting is one row saying
/// what is in force, its choices a list of their own.
#[test]
fn the_plus_menu_offers_attach_the_modes_and_the_views_and_a_pick_sets_the_mode() -> Check {
    let mut runtime = composer()?;
    let lines = sent(&runtime)?;
    tap(&mut runtime, PLUS)?;
    let menu = runtime.popup_menu().ok_or("the plus opened no menu")?;
    let said = |id: &str| menu.find(id).map(|item| item.title().to_owned());
    assert!(said("attach.image").is_some() && said("attach.file").is_some());
    assert_eq!(said("go.view").as_deref(), Some("View · Compact ›"));
    assert_eq!(said("go.mode").as_deref(), Some("Permissions · yolo ›"));
    assert!(
        menu.find("mode=ask").is_none(),
        "the modes are a list of their own"
    );
    runtime.resolve_popup(Some("go.view"))?;
    rest(&mut runtime);
    let views = runtime.popup_menu().ok_or("View opened no list")?;
    assert!(
        views
            .find("view=reasoning")
            .is_some_and(|item| !item.is_checked())
    );
    assert!(
        views
            .find("view=compact")
            .is_some_and(|item| item.is_checked())
    );
    runtime.resolve_popup(Some("back"))?;
    rest(&mut runtime);
    runtime.resolve_popup(Some("go.mode"))?;
    rest(&mut runtime);
    let modes = runtime.popup_menu().ok_or("Permissions opened no list")?;
    for id in ["mode=ask", "mode=auto"] {
        assert!(
            modes.find(id).is_some_and(|item| !item.is_checked()),
            "{id}"
        );
    }
    assert!(
        modes
            .find("mode=yolo")
            .is_some_and(|item| item.is_checked())
    );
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

/// The scene's composer with the app's folder at `dir` under the target directory, empty.
fn kept_in(dir: &str) -> Result<(Runtime<Win>, std::path::PathBuf), Box<dyn Error>> {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(dir);
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder)?;
    let runtime = composer()?;
    if let Some(disk) = runtime
        .state
        .hub
        .try_borrow_mut()?
        .panes
        .get_mut::<Disk>(None)
    {
        *disk = Disk::at(folder.join("settings.json"));
    }
    Ok((runtime, folder))
}

/// Picks Attach Image and answers the photo library with one JPEG.
fn photo(runtime: &mut Runtime<Win>) -> Check {
    photo_of(runtime, JPEG)
}

fn photo_of(runtime: &mut Runtime<Win>, bytes: &[u8]) -> Check {
    pick(runtime, "chat-8", "attach.image")?;
    assert!(runtime.file_dialog().is_some(), "the photo library opens");
    let photo = FileHandle::from_bytes("IMG_0042.jpeg", bytes.to_vec());
    runtime.resolve_file_dialog_handles(Some(vec![photo]))?;
    rest(runtime);
    Ok(())
}

#[test]
fn attach_image_keeps_the_photo_and_sends_its_bytes_for_a_far_host_to_read() -> Check {
    let (mut runtime, folder) = kept_in("plus-image")?;
    photo(&mut runtime)?;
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
    assert_eq!(std::fs::read(path)?, JPEG, "the kept file holds the photo");
    let sent = yd_core::address::attach::blocks(&hub.model.attached.things);
    let image = sent.first().ok_or("no block")?;
    assert_eq!(
        image["type"], "image",
        "the bytes, not a path the host cannot open: {sent:?}"
    );
    assert_eq!(image["mimeType"], "image/jpeg");
    let data = image["data"].as_str().ok_or("no data")?;
    // Base64 of a JPEG's FF D8 FF marker, and four characters for every three bytes.
    assert!(
        data.starts_with("/9j/") && data.len() == JPEG.len().div_ceil(3) * 4,
        "{}",
        data.len()
    );
    Ok(())
}

#[test]
fn a_photo_whose_bytes_are_not_its_type_goes_as_a_link_and_says_so() -> Check {
    let (mut runtime, folder) = kept_in("plus-mislabelled")?;
    photo_of(&mut runtime, PNG)?;
    let said =
        by_key(&runtime.elements(), "chat-8.composer.unattached").and_then(|e| e.text.clone());
    let want = "Sent as a link to its file, which only a host on this machine can open: \
                the image does not open as its type";
    assert_eq!(
        said.as_deref(),
        Some(want),
        "the box says the photo did not go whole"
    );
    let hub = runtime.state.hub.try_borrow()?;
    let sent = yd_core::address::attach::blocks(&hub.model.attached.things);
    let link = sent.first().ok_or("nothing attached")?;
    assert_eq!(
        link["type"], "resource_link",
        "not a block the server drops: {sent:?}"
    );
    let uri = link["uri"].as_str().ok_or("no uri")?;
    assert!(
        std::path::Path::new(uri).starts_with(folder.join("picked")),
        "{uri}"
    );
    Ok(())
}

#[test]
fn a_photo_the_full_tray_refuses_says_so_over_the_box_until_the_draft_changes() -> Check {
    let (mut runtime, _) = kept_in("plus-full")?;
    {
        let mut hub = runtime.state.hub.try_borrow_mut()?;
        for n in 0..yd_core::address::attach::MAX_ATTACHED {
            let address = Address::new(Kind::File, format!("src/{n}.rs"))?;
            let excerpt = None;
            let thing = yd_core::address::thing::Thing {
                label: format!("{n}.rs"),
                address,
                excerpt,
                image: None,
            };
            hub.model.attached.things.push(thing);
        }
    }
    photo(&mut runtime)?;
    let said = |runtime: &Runtime<Win>| {
        let shown = runtime.elements();
        by_key(&shown, "chat-8.composer.unattached").and_then(|e| e.text.clone())
    };
    assert_eq!(
        said(&runtime).as_deref(),
        Some("Not attached: 12 things are attached already")
    );
    tap(&mut runtime, "chat-8.composer.input")?;
    strike(&mut runtime, Key::Text("a".into()), Mods::default());
    assert_eq!(said(&runtime), None, "a new word in the box clears it");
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

fn view(runtime: &Runtime<Win>) -> Result<View, Box<dyn Error>> {
    Ok(View::of(&*runtime.state.hub.try_borrow()?))
}

#[test]
fn reasoning_opens_the_thoughts_and_compact_folds_them_again() -> Check {
    let mut runtime = phone_in(THINKS, usize::MAX, SIZE)?;
    let (pane, open) = opened(&runtime)?;
    assert_eq!(open, Vec::<String>::new(), "compact opens nothing");
    pick(&mut runtime, &pane, "view=reasoning")?;
    assert_eq!(view(&runtime)?, View::Reasoning);
    let (_, open) = opened(&runtime)?;
    assert!(!open.is_empty(), "the turn's thoughts are drawn whole");
    assert!(
        open.iter().all(|k| k.ends_with(".whole")),
        "and no step: {open:?}"
    );
    pick(&mut runtime, &pane, "view=compact")?;
    assert_eq!(opened(&runtime)?.1, Vec::<String>::new());
    pick(&mut runtime, &pane, "view=collapsed")?;
    assert_eq!(view(&runtime)?, View::Collapsed);
    let shown = runtime.elements();
    let steps = keys(&shown);
    assert!(
        !steps.iter().any(|k| k.contains(".step.")),
        "a run of steps is its one line: {steps:?}"
    );
    let line = |k: &&str| k.contains(".work.") && !k.ends_with(".rows") && !k.ends_with(".run");
    let line = steps.iter().find(|k| line(k)).ok_or("no line")?.to_string();
    tap(&mut runtime, &line)?;
    let open = |runtime: &Runtime<Win>| {
        keys(&runtime.elements())
            .iter()
            .any(|k| k.contains(".step."))
    };
    assert!(open(&runtime), "a press opens it");
    // Left open, the run would hold the next view off its tail.
    pick(&mut runtime, &pane, "view=compact")?;
    pick(&mut runtime, &pane, "view=collapsed")?;
    assert!(!open(&runtime), "another view and back finds it folded");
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
    // The open turn glides to the height verbose gives it; a press is taken inside it only.
    for _ in 0..180 {
        runtime.frame(1.0 / 60.0);
    }
    // The row's icon end: its middle names a file, whose press opens the file instead, and a
    // phone's row draws no verb.
    let shown = runtime.elements();
    let [x, y, _, h] = by_key(&shown, &row).ok_or("no step row")?.rect;
    let (x, y) = (x + 8.0, y + h / 2.0);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    rest(&mut runtime);
    let (_, open) = opened(&runtime)?;
    let after = open.iter().filter(|k| k.ends_with(".body")).count();
    assert_eq!(
        after + 1,
        before,
        "the pressed step folds; {row} still open: {open:?}"
    );
    Ok(())
}
