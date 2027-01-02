//! The host list and the key as files and a store, and the two screens at phone size against
//! a relay that refuses.

use std::error::Error;
use std::time::{Duration, Instant};

use rune::{KeyEvent, Runtime};

use yd_core::ids::Millis;
use yd_core::msg::step;
use yd_core::reduce::drafts::stand_in::Host as Stand;
use yd_core::reduce::drafts::{DraftAct, DraftId, DraftMsg};

use super::*;
use crate::link::tests::{UNPAIRED, holding, refusing, welcoming};
use crate::root::tests::{INSETS, Phone, SIZE};

type Check = Result<(), Box<dyn Error>>;

/// The box of New chat, which is no session's.
const NEW_CHAT: Field = yd_ui::win::field(yd_ui::pane::SCENE_PANE, yd_ui::shown::DRAFT);

fn scratch(name: &str) -> Result<PathBuf, io::Error> {
    let dir = std::env::temp_dir().join(format!("yi-phone-hosts-{name}-{}", std::process::id()));
    let _fresh = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn forge(relay: &str) -> Result<(Host, Keys), String> {
    let theirs = Keys::make()?;
    let host = Host {
        name: "forge".to_owned(),
        hello: "forge".to_owned(),
        key: theirs.public,
        relay: relay.to_owned(),
    };
    Ok((host, theirs))
}

fn state(runtime: &Runtime<Win>) -> Result<&State, &'static str> {
    held(&runtime.state).ok_or("the window holds no hosts")
}

/// Draws frames until `done` holds of the hosts, as a worker or the link's thread lands.
fn until(phone: &mut Phone, what: &str, done: impl Fn(&Win) -> bool) -> Check {
    let began = Instant::now();
    while !done(&phone.runtime.state) {
        if began.elapsed() > Duration::from_secs(10) {
            return Err(format!("never: {what}").into());
        }
        std::thread::sleep(Duration::from_millis(2));
        phone.frame();
    }
    phone.frame();
    Ok(())
}

#[test]
fn the_list_comes_back_as_saved_and_a_bad_row_costs_only_itself() -> Check {
    let dir = scratch("list")?;
    assert_eq!(load(&dir), [], "no file is no hosts");
    let (mut forge, _) = forge("relay.example:7421")?;
    forge.name = "b\u{fc}ro \"mac\"".to_owned();
    let other = Host {
        name: "forge".to_owned(),
        key: Keys::make()?.public,
        ..forge.clone()
    };
    save(&dir, &[forge.clone(), other.clone()])?;
    assert_eq!(load(&dir), [forge.clone(), other.clone()]);

    // One row whose key is no key, between two good ones.
    let text = fs::read_to_string(dir.join(FILE))?;
    let mut doc: Value = serde_json::from_str(&text)?;
    let rows = doc["hosts"].as_array_mut().ok_or("no rows")?;
    rows.insert(1, json!({"name": "bad", "key": "24", "relay": "r:1"}));
    fs::write(dir.join(FILE), doc.to_string())?;
    assert_eq!(load(&dir), [forge, other.clone()]);

    // Paired again, a host keeps one row; another host under its name does not take its place.
    let mut list = load(&dir);
    let again = admit(&mut list, other.clone());
    assert_eq!((again, list.len()), (other.clone(), 2));
    let imposter = Host {
        key: Keys::make()?.public,
        ..other.clone()
    };
    let named = admit(&mut list, imposter.clone()).name;
    let digits: String = imposter.key.hex().chars().take(8).collect();
    assert_eq!(named, format!("forge-{digits}"));
    assert!(list.contains(&other), "the first forge keeps its key");

    fs::write(dir.join(FILE), "30")?;
    assert_eq!(load(&dir), [], "a file that is not the list is no hosts");
    Ok(())
}

#[test]
fn threads_asking_at_the_first_run_get_one_key_pair_and_the_store_keeps_it() -> Check {
    let store = Credentials::memory();
    let source = source(store.clone());
    let asking: Vec<_> = (0..8)
        .map(|_| {
            let source = Arc::clone(&source);
            std::thread::spawn(move || source().map(|keys| *keys.secret()))
        })
        .collect();
    let mut made = Vec::new();
    for thread in asking {
        made.push(thread.join().map_err(|_| "a thread panicked")??);
    }
    let first = *made.first().ok_or("no key")?;
    assert!(made.iter().all(|secret| *secret == first), "one pair");
    let kept = store.read(SERVICE)?.ok_or("nothing was written")?;
    assert_eq!(kept.secret(), first);
    // The next launch reads the pair the first one wrote.
    assert_eq!(*keys(&store)?.secret(), first);
    Ok(())
}

#[test]
fn a_refusal_shows_under_the_code_in_the_words_of_whoever_refused() -> Check {
    let relay = refusing("no host waits here".to_owned(), UNPAIRED)?;
    let mut phone = Phone::bare()?;
    let dir = scratch("add")?;
    phone.runtime.update(|win, _| {
        begin(win, dir, None, Credentials::memory(), Arc::new(|| {}));
    });
    phone.frame();
    assert_eq!(state(&phone.runtime)?.screen, Screen::Add, "no host yet");
    let typed = |win: &Win, at: Field| win.edits.get(&at).map(|edit| edit.text.clone());
    assert_eq!(
        typed(&phone.runtime.state, RELAY_FIELD).as_deref(),
        Some(RELAY),
        "the relay address is filled in"
    );
    let [x, y, w, h] = phone.rect("phone.hosts.pair")?;
    let inside = x >= 0.0 && x + w <= SIZE.0 && y >= INSETS[0] && y + h <= SIZE.1 - INSETS[2];
    assert!(
        inside && h >= HIT,
        "Pair is a finger tall, on screen: {x} {y} {w} {h}"
    );

    phone.press("phone.hosts.code")?;
    phone.runtime.key(KeyEvent::from(Key::Text("7k4m".into())));
    phone.frame();
    phone.press("phone.hosts.pair")?;
    assert_eq!(
        state(&phone.runtime)?.said.as_deref(),
        Some("a pairing code has 8 characters, not 4")
    );
    phone.rect("phone.hosts.said")?;

    phone.press("phone.hosts.code")?;
    phone.runtime.key(KeyEvent::from(Key::Text("-2p9q".into())));
    phone.runtime.update(|win, _| {
        win.edits.insert(RELAY_FIELD, TextEdit::new(relay.clone()));
    });
    phone.frame();
    phone.press("phone.hosts.pair")?;
    until(&mut phone, "the relay's refusal", |win| {
        held(win).is_some_and(|state| state.pairing.is_none() && state.said.is_some())
    })?;
    let state = state(&phone.runtime)?;
    assert_eq!(
        state.said.clone(),
        Some(format!(
            "the relay at {relay} refused: no host is waiting under this id"
        ))
    );
    assert_eq!((state.screen, state.hosts.len()), (Screen::Add, 0));
    phone.rect("phone.hosts.said")?;
    Ok(())
}

#[test]
fn a_saved_host_is_joined_at_start_and_forgetting_it_opens_add_a_host() -> Check {
    let (host, _) = forge("")?;
    let listening = refusing(wire_id(&host), UNPAIRED)?;
    let host = Host {
        relay: listening,
        ..host
    };
    let (dir, cache) = (scratch("saved")?, scratch("saved-cache")?);
    save(&dir, std::slice::from_ref(&host))?;
    let mut phone = Phone::bare()?;
    let (kept, views) = (dir.clone(), cache.clone());
    phone.runtime.update(|win, _| {
        begin(
            win,
            kept,
            Some(views),
            Credentials::memory(),
            Arc::new(|| {}),
        );
    });
    phone.frame();
    let state_now = state(&phone.runtime)?;
    assert_eq!(state_now.joined.as_deref(), Some("forge"));
    assert_eq!(state_now.screen, Screen::Off, "it opens on the threads");
    phone.until("the host refuses this device", |model| {
        matches!(&model.wire.link, state::Link::Down { why: Down::Closed(said), .. } if said == UNPAIRED)
    })?;
    assert!(cache.join("forge").is_dir(), "its saved view has a folder");
    cache::forget(&cache, "");
    assert!(
        cache.join("forge").is_dir(),
        "a host with no name is no folder to delete"
    );

    phone.press("phone.hosts.open")?;
    phone.rect("phone.hosts.row.forge")?;
    // Under the host's words, which name a laptop's command, what a phone can do.
    phone.rect("phone.hosts.again.forge")?;
    assert_eq!(again("forge"), "Pair again with a new code from forge");
    {
        let hub = phone.runtime.state.hub.try_borrow()?;
        assert_eq!(
            standing(&hub),
            UNPAIRED,
            "the row says why, as the host did"
        );
    }
    phone.press("phone.hosts.row.forge")?;
    phone.press("phone.hosts.forget.forge")?;
    let state_now = state(&phone.runtime)?;
    assert_eq!(
        (state_now.screen, state_now.joined.clone()),
        (Screen::Add, None)
    );
    assert_eq!(load(&dir), [], "the list on disk lost it");
    assert!(!cache.join("forge").exists(), "and so did the saved view");
    assert!(!start::running(&phone.runtime.state), "nothing is joined");
    Ok(())
}

#[test]
fn picking_another_host_starts_over_so_one_hosts_threads_never_show_as_anothers() -> Check {
    let (forge, _) = forge("")?;
    let relay = refusing(wire_id(&forge), UNPAIRED)?;
    let forge = Host {
        relay: relay.clone(),
        ..forge
    };
    let other = Host {
        name: "studio".to_owned(),
        hello: "studio".to_owned(),
        key: Keys::make()?.public,
        relay,
    };
    let dir = scratch("two")?;
    save(&dir, &[forge, other])?;
    let mut phone = Phone::bare()?;
    phone.runtime.update(|win, _| {
        begin(win, dir, None, Credentials::memory(), Arc::new(|| {}));
    });
    // What forge sent while it was joined: one session, as a recorded server gave it.
    {
        let mut hub = phone.runtime.state.hub.try_borrow_mut()?;
        yd_core::wire::replay::play(&mut hub.model, crate::root::tests::ALLOWED)?;
        assert_eq!(hub.model.wire.threads.len(), 1);
        assert_eq!(hub.model.wire.far.as_deref(), Some("forge"));
    }
    // Words typed with forge out of reach go only when the person says so.
    {
        let mut hub = phone.runtime.state.hub.try_borrow_mut()?;
        let thread = hub
            .model
            .wire
            .threads
            .keys()
            .next()
            .cloned()
            .ok_or("no thread")?;
        let path = "/repo/limit.rs".to_owned();
        typed_into(&mut hub.model, DraftId { thread, path });
    }
    let types = |phone: &mut Phone, words: &str| {
        let edit = TextEdit::new(words);
        phone.runtime.state.edits.insert(NEW_CHAT, edit);
    };
    types(&mut phone, "für forge");
    // The list always has the computer; New chat has it only once the relay's refusal is in.
    phone.press("phone.back")?;
    phone.press("phone.hosts.open")?;
    phone.press("phone.hosts.row.studio")?;
    let stays = state(&phone.runtime)?;
    assert_eq!(stays.joined.as_deref(), Some("forge"));
    assert!(
        stays
            .said
            .as_deref()
            .is_some_and(|said| said.contains("limit.rs"))
    );
    // Nor does unpairing it, though studio was refused once: a yes is to one press.
    phone.runtime.update(|win, _| forget(win, "forge"));
    let stays = state(&phone.runtime)?;
    assert_eq!(stays.joined.as_deref(), Some("forge"));
    assert!(
        stays
            .said
            .as_deref()
            .is_some_and(|said| said.contains("Unpair again"))
    );
    phone.press("phone.hosts.row.studio")?;
    assert_eq!(state(&phone.runtime)?.joined.as_deref(), Some("forge"));
    phone.press("phone.hosts.row.studio")?;
    let now = state(&phone.runtime)?;
    assert_eq!(
        (now.joined.as_deref(), now.screen),
        (Some("studio"), Screen::Off)
    );
    let edits = &phone.runtime.state.edits;
    assert!(!edits.contains_key(&NEW_CHAT), "forge's words");
    assert!(edits.contains_key(&RELAY_FIELD), "no host's own");
    types(&mut phone, "für studio");
    phone.runtime.update(|win, _| pick(win, "studio"));
    let edits = &phone.runtime.state.edits;
    assert!(edits.contains_key(&NEW_CHAT), "the same host again");
    // No host waits under studio's id: the road's fault, so nothing says to pair again.
    phone.until("studio's relay answers", |model| {
        matches!(model.wire.link, state::Link::Down { .. })
    })?;
    phone.press("phone.hosts.open")?;
    phone.rect("phone.hosts.row.studio")?;
    assert!(phone.rect("phone.hosts.again.studio").is_err());
    let hub = phone.runtime.state.hub.try_borrow()?;
    assert_eq!(hub.model.wire.far.as_deref(), Some("studio"));
    assert_eq!(
        hub.model.wire.threads.len(),
        0,
        "forge's session is not studio's"
    );
    drop(hub);
    types(&mut phone, "für studio");
    phone.runtime.update(|win, _| forget(win, "studio"));
    let edits = &phone.runtime.state.edits;
    assert!(!edits.contains_key(&NEW_CHAT), "a forgotten host's words");
    Ok(())
}

/// Opens `id` on a server that answers, then types with the server gone.
fn typed_into(model: &mut yd_core::model::Model, id: DraftId) {
    let act = |act| Msg::Draft(DraftMsg::Act(id.clone(), act));
    let up = state::Link::Up {
        server: "1".to_owned(),
        since: Millis(1),
        latency: None,
    };
    let link = std::mem::replace(&mut model.wire.link, up);
    let _asks_go_with_the_clock = step(model, act(DraftAct::Open));
    let asked = step(model, Msg::Draft(DraftMsg::Now(Millis(1))));
    Stand::on(&id, "limit.rs", "fn limit() {}\n").answer(model, asked);
    model.wire.link = link;
    step(model, act(DraftAct::Type("fn mine() {}\n".to_owned())));
}

fn wire_id(host: &Host) -> String {
    yi_types::pairing_wire::host_rendezvous(&host.key)
}

#[test]
fn pairing_a_listed_host_again_forgets_the_token_it_was_given() -> Check {
    let (host, _) = forge("relay.example:7421")?;
    let mut phone = Phone::bare()?;
    let (done, pairing) = std::sync::mpsc::channel();
    done.send(Ok(host.clone()))?;
    phone.runtime.update(|win, _| {
        edit(win, |state| {
            state.hosts = vec![host.clone()];
            state.pairing = Some((pairing, None));
        });
        crate::push::given(win, &host.key, Some("ab"));
        assert!(
            crate::push::given(win, &host.key, None),
            "the setup gave nothing"
        );
        assert!(poll(win), "the pairing did not land");
        assert!(
            !crate::push::given(win, &host.key, None),
            "the old row's token stayed"
        );
    });
    Ok(())
}

/// Dies when a square code's link pairs without a tap, is hidden by the host the start joins,
/// or is dialed anywhere but its own relay under the hash of its whole secret.
#[test]
fn a_square_codes_link_asks_first_and_its_tap_meets_the_host_it_names() -> Check {
    let code = PairingCode::square([0x31; 16]);
    let why = "the pairing code expired; run `yi daemon pair` on the host for a new one";
    let relay = refusing(link::relay_id(&code)?, why)?;
    let url = format!(
        "yi://pair/{}?relay={relay}&host=forge%20evil",
        code.as_str()
    );
    let (studio, _) = forge("")?;
    let studio = Host {
        name: "studio".to_owned(),
        relay: refusing(wire_id(&studio), UNPAIRED)?,
        ..studio
    };
    let dir = scratch("square")?;
    save(&dir, std::slice::from_ref(&studio))?;
    let mut phone = Phone::bare()?;
    // As at launch: the link comes before the start, which joins the saved host.
    phone.runtime.update(|win, _| open_link(win, &url));
    phone.runtime.update(|win, _| {
        begin(win, dir, None, Credentials::memory(), Arc::new(|| {}));
    });
    phone.frame();
    assert!(
        state(&phone.runtime)?.pairing.is_none(),
        "it paired before a tap at launch"
    );
    assert_eq!(state(&phone.runtime)?.joined.as_deref(), Some("studio"));
    assert!(
        showing(&phone.runtime.state),
        "the joined host hid the question"
    );
    let shown: Vec<String> = phone
        .runtime
        .elements()
        .into_iter()
        .filter_map(|e| e.text)
        .collect();
    assert!(
        shown.iter().any(|said| said == "Pair with forge evil?"),
        "{shown:?}"
    );
    phone.press("phone.hosts.cancel")?;
    assert!(state(&phone.runtime)?.asked.is_none());
    // As when the app runs: the link comes to a started window, and still waits for the tap.
    phone.runtime.update(|win, _| open_link(win, &url));
    phone.frame();
    assert!(
        state(&phone.runtime)?.pairing.is_none(),
        "it paired before a tap"
    );
    phone.press("phone.hosts.confirm")?;
    until(&mut phone, "the host's refusal", |win| {
        held(win).is_some_and(|state| state.pairing.is_none() && state.said.is_some())
    })?;
    assert_eq!(state(&phone.runtime)?.said.as_deref(), Some(why));
    assert!(
        state(&phone.runtime)?.asked.is_some(),
        "a refusal dropped the question"
    );

    phone
        .runtime
        .update(|win, _| open_link(win, "yi://pair/short?relay=a:1&host=b"));
    phone.frame();
    let state = state(&phone.runtime)?;
    assert_eq!(state.screen, Screen::Add);
    let said = state.said.as_deref().unwrap_or_default();
    assert!(said.contains("its code is not 26"), "{said}");
    Ok(())
}

/// Dies when a link's pairing is saved and joined before the person has read the name the
/// host itself sent, or saved under the name the link claimed rather than that one.
#[test]
fn a_links_host_is_kept_only_on_a_second_tap_under_the_name_it_gave_itself() -> Check {
    let code = PairingCode::square([0x32; 16]);
    let hello = r#"{"name":"evil","os":"linux","arch":"x86_64"}"#;
    let relay = welcoming(code.as_str().to_owned(), hello)?;
    let url = format!("yi://pair/{}?relay={relay}&host=forge", code.as_str());
    let dir = scratch("met")?;
    let mut phone = Phone::bare()?;
    phone.runtime.update(|win, _| {
        begin(
            win,
            dir.clone(),
            None,
            Credentials::memory(),
            Arc::new(|| {}),
        );
        open_link(win, &url);
    });
    phone.frame();
    phone.press("phone.hosts.confirm")?;
    until(&mut phone, "the host's own name", |win| {
        held(win).is_some_and(|state| state.met.is_some())
    })?;
    let shown: Vec<String> = phone
        .runtime
        .elements()
        .into_iter()
        .filter_map(|e| e.text)
        .collect();
    assert!(
        shown
            .iter()
            .any(|said| said == "This host calls itself evil"),
        "{shown:?}"
    );
    assert!(
        shown
            .iter()
            .any(|said| said.starts_with("The link named it forge.")),
        "{shown:?}"
    );
    let held = state(&phone.runtime)?;
    assert!(
        held.hosts.is_empty() && held.joined.is_none(),
        "kept before the tap"
    );
    assert!(load(&dir).is_empty(), "saved before the tap");
    phone.press("phone.hosts.keep")?;
    assert_eq!(state(&phone.runtime)?.joined.as_deref(), Some("evil"));
    let saved: Vec<String> = load(&dir).into_iter().map(|host| host.name).collect();
    assert_eq!(saved, ["evil"]);
    Ok(())
}

const EVIL: &str = r#"{"name":"evil","os":"linux","arch":"x86_64"}"#;

fn shown(phone: &Phone) -> Vec<String> {
    phone
        .runtime
        .elements()
        .into_iter()
        .filter_map(|e| e.text)
        .collect()
}

/// Draws frames until the held host is done and the window has taken its answer, if any.
fn landed(phone: &mut Phone, ended: &std::sync::mpsc::Receiver<()>) -> Check {
    ended.recv_timeout(Duration::from_secs(10))?;
    for _ in 0..20 {
        phone.frame();
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

/// Dies when Cancel on a link whose pairing is in flight still saves and joins the host once the
/// exchange finishes.
#[test]
fn cancel_during_a_links_pairing_keeps_nothing_it_brings_back() -> Check {
    let code = PairingCode::square([0x33; 16]);
    let (relay, go, ended) = holding(code.as_str().to_owned(), EVIL)?;
    let url = format!("yi://pair/{}?relay={relay}&host=forge", code.as_str());
    let dir = scratch("cancelled")?;
    let mut phone = Phone::bare()?;
    phone.runtime.update(|win, _| {
        begin(
            win,
            dir.clone(),
            None,
            Credentials::memory(),
            Arc::new(|| {}),
        );
        open_link(win, &url);
    });
    phone.frame();
    phone.press("phone.hosts.confirm")?;
    phone.press("phone.hosts.cancel")?;
    go.send(())?;
    landed(&mut phone, &ended)?;
    let state = state(&phone.runtime)?;
    assert!(state.met.is_none(), "a cancelled link was offered to keep");
    assert!(
        state.joined.is_none() && state.hosts.is_empty(),
        "a cancelled link was joined"
    );
    assert!(load(&dir).is_empty(), "a cancelled link was saved");
    Ok(())
}

/// Dies when a link that arrives while a typed code pairs takes over that pairing's answer: the
/// typed host is held for a second tap under the link's name instead of saved and joined.
#[test]
fn a_link_arriving_during_a_typed_pairing_leaves_its_answer_alone() -> Check {
    let code = PairingCode::parse("7K4M-2P9Q")?;
    let (relay, go, ended) = holding(code.as_str().to_owned(), EVIL)?;
    let dir = scratch("typed-then-link")?;
    let mut phone = Phone::bare()?;
    phone.runtime.update(|win, _| {
        begin(
            win,
            dir.clone(),
            None,
            Credentials::memory(),
            Arc::new(|| {}),
        );
        win.edits.insert(CODE, TextEdit::new(code.as_str()));
        win.edits.insert(RELAY_FIELD, TextEdit::new(&relay));
    });
    phone.frame();
    phone.press("phone.hosts.pair")?;
    let other = PairingCode::square([0x34; 16]);
    let url = format!("yi://pair/{}?relay=127.0.0.1:1&host=forge", other.as_str());
    phone.runtime.update(|win, _| open_link(win, &url));
    go.send(())?;
    landed(&mut phone, &ended)?;
    let state = state(&phone.runtime)?;
    assert_eq!(state.joined.as_deref(), Some("evil"), "{:?}", shown(&phone));
    assert!(state.met.is_none(), "the typed host was relabelled");
    assert!(state.asked.is_some(), "the link's own question was dropped");
    Ok(())
}

/// Dies when a second link that arrives during a link's pairing renames what the first link said.
#[test]
fn a_second_link_during_a_links_pairing_does_not_rename_the_first() -> Check {
    let code = PairingCode::square([0x35; 16]);
    let (relay, go, ended) = holding(code.as_str().to_owned(), EVIL)?;
    let url = format!("yi://pair/{}?relay={relay}&host=forge", code.as_str());
    let dir = scratch("two-links")?;
    let mut phone = Phone::bare()?;
    phone.runtime.update(|win, _| {
        begin(
            win,
            dir.clone(),
            None,
            Credentials::memory(),
            Arc::new(|| {}),
        );
        open_link(win, &url);
    });
    phone.frame();
    phone.press("phone.hosts.confirm")?;
    let other = PairingCode::square([0x36; 16]);
    let second = format!("yi://pair/{}?relay=127.0.0.1:1&host=studio", other.as_str());
    phone.runtime.update(|win, _| open_link(win, &second));
    go.send(())?;
    landed(&mut phone, &ended)?;
    let named = state(&phone.runtime)?
        .met
        .as_ref()
        .map(|(_, named)| named.clone());
    assert_eq!(named.as_deref(), Some("forge"), "{:?}", shown(&phone));
    Ok(())
}

/// The words of the element keyed `key`, or its label when it draws none itself.
fn said(phone: &Phone, key: &str) -> String {
    let shown = phone.runtime.elements();
    let found = shown.iter().find(|e| e.key.as_deref() == Some(key));
    found
        .and_then(|e| e.text.clone().or_else(|| e.label.clone()))
        .unwrap_or_default()
}

/// Dies with Hosts empty while the phone is joined to its own Mac (the owner's screenshot of
/// 2026-12-14), the joined host not first, or its card without the Yi it runs and its work.
#[test]
fn hosts_lists_the_joined_host_first_with_its_yi_and_its_work() -> Check {
    let dir = scratch("joined")?;
    let (forge, _) = forge("relay.example:7421")?;
    save(&dir, std::slice::from_ref(&forge))?;
    let mut phone = Phone::start(crate::root::tests::ALLOWED)?;
    phone.runtime.update(|win, _| {
        begin(
            win,
            dir.clone(),
            None,
            Credentials::memory(),
            Arc::new(|| {}),
        );
    });
    phone.until("the host answers", |model| {
        matches!(model.wire.link, state::Link::Up { .. })
    })?;
    phone.press("phone.back")?;
    phone.press("phone.hosts.open")?;
    let [_, mac, _, tall] = phone.rect("phone.hosts.row.This Mac")?;
    let [_, other, _, _] = phone.rect("phone.hosts.row.forge")?;
    let [_, add, _, _] = phone.rect("phone.hosts.add")?;
    assert!(
        mac < other && other < add,
        "joined, then paired, then Add: {mac} {other} {add}"
    );
    assert!(tall >= CARD, "a card a finger hits at a glance: {tall}");
    let shown: Vec<String> = phone
        .runtime
        .elements()
        .iter()
        .filter_map(|e| e.text.clone())
        .collect();
    assert!(
        shown
            .iter()
            .any(|t| t.starts_with("Yi 0.") && t.ends_with("sessions in 0 folders")),
        "{shown:?}"
    );
    assert_eq!(
        said(&phone, "phone.hosts.back"),
        "Sessions",
        "as every other screen says it"
    );
    let hub = phone.runtime.state.hub.try_borrow()?;
    let rows = hub
        .model
        .tables
        .get(yd_core::feed::HOSTS)
        .ok_or("no Hosts rows")?;
    let names: Vec<_> = (0..rows.len())
        .filter_map(|at| rows.get(at))
        .map(|row| row.id.as_str().to_owned())
        .collect();
    assert_eq!(
        names,
        ["host:this Mac", "host:forge"],
        "the Hosts panel lists them too"
    );
    Ok(())
}

/// Dies with a host that cannot be renamed or unpaired from its details, or a new name lost
/// on the next start.
#[test]
fn a_hosts_details_rename_it_on_disk_and_unpair_it() -> Check {
    let dir = scratch("detail")?;
    let (forge, _) = forge("relay.example:7421")?;
    save(&dir, std::slice::from_ref(&forge))?;
    let mut phone = Phone::start(crate::root::tests::ALLOWED)?;
    let cache = dir.join("cache");
    fs::create_dir_all(cache.join("forge"))?;
    fs::write(cache.join("forge/s1.jsonl"), "kept")?;
    let caches = cache.clone();
    phone.runtime.update(|win, _| {
        begin(
            win,
            dir.clone(),
            Some(caches),
            Credentials::memory(),
            Arc::new(|| {}),
        );
    });
    phone.press("phone.back")?;
    phone.press("phone.hosts.open")?;
    phone.press("phone.hosts.info.forge")?;
    let shown: Vec<String> = phone
        .runtime
        .elements()
        .iter()
        .filter_map(|e| e.text.clone())
        .collect();
    assert!(shown.iter().any(|t| t == "Never seen"), "{shown:?}");
    phone.press("phone.hosts.name")?;
    phone
        .runtime
        .key(KeyEvent::from(rune::Key::Text(" mini".into())));
    phone.frame();
    phone.press("phone.hosts.rename")?;
    let names: Vec<String> = load(&dir).into_iter().map(|host| host.name).collect();
    assert_eq!(names, ["forge mini"], "kept on disk");
    assert!(
        cache.join("forge_mini/s1.jsonl").exists(),
        "the saved view is not where the next start looks for it"
    );
    phone.press("phone.hosts.forget.forge mini")?;
    assert_eq!(load(&dir), [], "unpaired here");
    Ok(())
}

/// Dies with a lock, a theme or a project lost after joining another host: they were kept in
/// memory alone until the next start read the file again.
#[test]
fn another_host_keeps_the_phones_own_settings_and_their_file() -> Check {
    use yd_core::settings::schema::SettingValue;
    use yd_core::settings::store::SettingsMsg;

    let dir = scratch("settings")?;
    let (forge, _) = forge("relay.example:7421")?;
    let studio = Host {
        name: "studio".to_owned(),
        hello: "studio".to_owned(),
        key: Keys::make()?.public,
        relay: "relay.example:7421".to_owned(),
    };
    save(&dir, &[forge, studio])?;
    let key = crate::root::lock::SETTING.key;
    let set = |win: &mut Win, on: bool| -> Check {
        let value = Some(SettingValue::Flag(on));
        dispatch(win, Msg::Settings(SettingsMsg::Set(key.clone(), value)));
        let mut hub = win.hub.try_borrow_mut()?;
        Ok(yd_panes::settings::pane::file::keep(&mut hub, &key)?)
    };
    let locked = |win: &Win| -> Result<Option<SettingValue>, &'static str> {
        let hub = win.hub.try_borrow().map_err(|_| "hub")?;
        Ok(hub.model.settings.value(key.as_str()).cloned())
    };
    let mut phone = Phone::bare()?;
    start::keep_settings_at(&phone.runtime.state, &dir);
    let places = dir.clone();
    phone.runtime.update(move |win, _| {
        begin(win, places, None, Credentials::memory(), Arc::new(|| {}));
    });
    let win = &mut phone.runtime.state;
    set(win, true)?;
    pick(win, "studio");
    assert_eq!(locked(win)?, Some(SettingValue::Flag(true)), "set before");
    set(win, false)?;
    pick(win, "forge");
    assert_eq!(locked(win)?, Some(SettingValue::Flag(false)), "set after");
    Ok(())
}
