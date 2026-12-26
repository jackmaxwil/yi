//! The composer's own states over [`super::mockup`]'s thread: what its keys and pastes leave.

use yd_core::ids::ThreadId;
use yd_ui::pane::SCENE_PANE;
use yd_ui::win::Hub;

use crate::chat::composer::Draft;
use crate::chat::composer::history::{Recall, opened, prompts};

/// Puts `words` in the scene pane's box.
fn typed(hub: &mut Hub, words: &str) {
    if let Some(draft) = hub.panes.get_mut::<Draft>(Some(SCENE_PANE)) {
        draft.0.replace_text(words.to_owned());
    }
}

/// Ctrl-R and `endpoint` typed in an empty box: the line says the search and the box its match.
pub(crate) fn history_search(hub: &mut Hub) {
    super::mockup(hub);
    let id = ThreadId::new(super::THREAD);
    let said = hub
        .model
        .wire
        .threads
        .get(&id)
        .map(prompts)
        .unwrap_or_default();
    let recall = hub.panes.get_mut::<Recall>(Some(SCENE_PANE));
    let shown = recall.and_then(|recall| opened(recall, &said, "endpoint"));
    typed(hub, &shown.unwrap_or_default());
}

/// A forty-line paste after a word: the box shows its marker, not the paste.
pub(crate) fn paste_folded(hub: &mut Hub) {
    super::mockup(hub);
    typed(hub, "Why does this fail? [Paste #1, +40 lines]");
}

/// A screenshot pasted into the box: its chip waits in the tray above it, the box empty.
pub(crate) fn image_pasted(hub: &mut Hub) {
    use yd_core::address::attach::AttachMsg;
    use yd_core::address::thing::Thing;
    use yd_core::address::uri::Address;
    use yd_core::kind::Kind;
    super::mockup(hub);
    let path = "/Users/me/Library/Application Support/Yi Desktop/pasted/image-5f1c.png";
    let Ok(address) = Address::new(Kind::File, path) else {
        return;
    };
    let label = "Pasted image 1440×900".to_owned();
    let thing = Thing {
        label,
        address,
        excerpt: None,
        image: None,
    };
    let _ = yd_core::msg::step(
        &mut hub.model,
        yd_core::msg::Msg::Attach(AttachMsg::Toggle(thing)),
    );
}

/// Two messages typed while the recorded turn runs: one it was given, one that waits for its end
/// with a file.
pub(crate) fn queued(hub: &mut Hub) {
    use yd_core::address::attach::AttachMsg;
    use yd_core::address::thing::Thing;
    use yd_core::address::uri::Address;
    use yd_core::command::table::{Route, Run, Target};
    use yd_core::kind::Kind;
    use yd_core::msg::Msg;
    use yd_core::reduce::step::commands::{PROMPT, STEER};
    super::streaming(hub);
    let id = hub.model.wire.threads.keys().next().cloned();
    let to = id.and_then(|id| Address::new(Kind::Thread, id.as_str()).ok());
    let (Some(to), Ok(file)) = (to, Address::new(Kind::File, "docs/guide.md")) else {
        return;
    };
    let thing = Thing {
        label: "guide.md".to_owned(),
        address: file,
        excerpt: None,
        image: None,
    };
    let says = |command, words: &str| {
        let run = Run {
            command,
            target: Target::Thing(to.clone()),
            text: Some(words.to_owned()),
        };
        Msg::Command(Route::Wire, run)
    };
    let steer = "Keep the old name as an alias, and say in the changelog that it goes next year";
    for msg in [
        says(STEER, steer),
        Msg::Attach(AttachMsg::Toggle(thing)),
        says(PROMPT, "Then bring the guide in line"),
        Msg::Attach(AttachMsg::Clear),
    ] {
        let _ = yd_core::msg::step(&mut hub.model, msg);
    }
}
