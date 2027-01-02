//! The link a push carries over a table, and what the app gives a host over a recorded daemon.

use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use rune::credentials::Credentials;
use serde_json::Value;
use yd_core::command::table::{Route, Run};
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_core::reduce::step::commands::{NEW, PROMPT};
use yd_panes::thread_list;
use yd_ui::win::dispatch;

use super::*;
use crate::hosts::{self, Host, Screen, State as Hosts};
use crate::link::Keys;
use crate::root::tests::{ALLOWED, Phone};

type Check = Result<(), Box<dyn Error>>;

const SESSION: &str = "01a1de97-c166-7d2e-9ca8-5dee496589e1";
const GATEWAY_FOR_TESTS: &str = "https://gateway.example/";

fn host(name: &str, hello: &str) -> Result<Host, String> {
    Ok(Host {
        name: name.to_owned(),
        hello: hello.to_owned(),
        key: Keys::make()?.public,
        relay: "127.0.0.1:1".to_owned(),
    })
}

fn forge() -> Result<Host, String> {
    host("forge", "forge")
}

#[test]
fn a_link_names_a_paired_host_by_what_it_calls_itself_and_a_well_formed_session() -> Check {
    let known = [forge()?];
    let ok = parse(&format!("yi://session/forge/{SESSION}"), &known);
    let target = Target {
        host: known[0].key,
        name: "forge".to_owned(),
        session: ThreadId::new(SESSION),
    };
    assert_eq!(ok, Ok(target));
    let refused = |link: &str| parse(link, &known);
    let missing = || Refused::UnknownHost("attic".to_owned());
    assert_eq!(refused("yi://session/attic/s_41"), Err(missing()));
    assert_eq!(refused("yi://session/forge/"), Err(Refused::BadId));
    assert_eq!(refused("yi://session/forge/a/b"), Err(Refused::BadId));
    assert_eq!(refused("yi://session/forge/s 41"), Err(Refused::BadId));
    assert_eq!(refused("yi://session/forge/s\u{e9}"), Err(Refused::BadId));
    let long = format!("yi://session/forge/{}", "a".repeat(ID_MAX + 1));
    assert_eq!(refused(&long), Err(Refused::BadId));
    let longest = format!("yi://session/forge/{}", "a".repeat(ID_MAX));
    assert!(refused(&longest).is_ok(), "the limit itself is allowed");
    let others = [
        "yi://pair/x",
        "https://session/forge/s",
        "yi://session/forge",
        "yi://session//s",
        "",
    ];
    for other in others {
        assert_eq!(refused(other), Err(Refused::NotALink), "{other}");
    }
    Ok(())
}

#[test]
fn a_second_host_that_called_itself_forge_is_renamed_on_the_phone_and_still_found_by_its_own_name()
-> Check {
    let renamed = host("forge-2", "forge")?;
    let link = format!("yi://session/forge/{SESSION}");
    let found = parse(&link, std::slice::from_ref(&renamed))?;
    assert_eq!((found.host, found.name.as_str()), (renamed.key, "forge-2"));
    let both = [forge()?, renamed];
    let shared = parse(&link, &both)
        .err()
        .ok_or("a shared name was guessed")?;
    assert_eq!(shared, Refused::SharedName("forge".to_owned()));
    assert_eq!(
        shared.to_string(),
        "two or more paired hosts are called forge: open the session from that host's row"
    );
    Ok(())
}

#[test]
fn a_refused_links_text_loses_what_hides_ink_and_is_cut_with_its_cut_said() -> Check {
    let wild = format!(
        "yi://session/\u{202e}{}\u{200b}evil\u{7}/s",
        "h".repeat(300)
    );
    let said = parse(&wild, &[]).err().ok_or("accepted")?.to_string();
    assert!(
        !said.contains(['\u{202e}', '\u{200b}', '\u{7}']),
        "{said:?}"
    );
    assert!(said.ends_with("… (cut at 200 characters)"), "{said:?}");
    assert!(said.chars().count() < 260, "{}", said.chars().count());
    let short = parse("yi://session/a\u{202e}b/s", &[])
        .err()
        .ok_or("accepted")?;
    assert_eq!(short.to_string(), "this device is not paired with ab");
    Ok(())
}

fn scratch(name: &str) -> Result<std::path::PathBuf, std::io::Error> {
    let dir = std::env::temp_dir().join(format!("yi-phone-push-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// A phone joined to the recorded host as "forge", beside a paired "attic", with a gateway known.
fn joined(name: &str) -> Result<(Phone, [Host; 2]), Box<dyn Error>> {
    let mut phone = Phone::start(ALLOWED)?;
    phone.until("the host answers", |model| {
        matches!(model.wire.link, Link::Up { .. })
    })?;
    let list = [forge()?, host("attic", "attic")?];
    let dir = scratch(name)?;
    hosts::save(&dir, &list)?;
    phone.runtime.update(|win, _| {
        hosts::begin(win, dir, None, Credentials::memory(), Arc::new(|| {}));
    });
    let state = phone.runtime.state.local.get_mut::<Hosts>(None);
    state.ok_or("no hosts")?.joined = Some("forge".to_owned());
    phone.runtime.update(|win, _| {
        edit(win, |state| {
            state.gateway = Some(GATEWAY_FOR_TESTS.to_owned())
        });
    });
    Ok((phone, list))
}

/// The registrations the host heard after `frames` more frames: time for a send to arrive.
fn registered(phone: &mut Phone, frames: usize) -> Vec<Value> {
    for _ in 0..frames {
        phone.frame();
        std::thread::sleep(Duration::from_millis(5));
    }
    let heard = phone.heard.try_iter();
    heard
        .filter(|frame| frame["method"] == "_yi/push_register")
        .collect()
}

fn give(phone: &mut Phone, bytes: &[u8]) {
    token(&mut phone.runtime.state, Ok(bytes.to_vec()));
}

#[test]
fn with_no_gateway_the_app_asks_for_no_token_and_registers_nothing() -> Check {
    let (mut phone, _) = joined("none")?;
    phone.runtime.update(|win, _| {
        edit(win, |state| state.gateway = None);
    });
    give(&mut phone, &[0xab]);
    assert!(
        registered(&mut phone, 40).is_empty(),
        "a token went nowhere"
    );
    let asked = edit(&mut phone.runtime.state, |state| state.asked);
    assert_eq!(asked, Some(false), "the system was asked for a token");
    Ok(())
}

#[test]
fn a_token_goes_to_the_host_once_and_again_when_it_changes() -> Check {
    let (mut phone, _) = joined("token")?;
    assert!(registered(&mut phone, 20).is_empty(), "no token yet");
    give(&mut phone, &[0xab, 0x01]);
    let first = registered(&mut phone, 40);
    assert_eq!(first.len(), 1, "{first:?}");
    let params = &first[0]["params"];
    assert_eq!(params["token"], "ab01");
    assert_eq!(params["gateway"], GATEWAY_FOR_TESTS);
    assert!(["sandbox", "production"].contains(&params["environment"].as_str().unwrap_or("")));
    give(&mut phone, &[0xab, 0x01]);
    let again = registered(&mut phone, 40);
    assert!(again.is_empty(), "the same token is not sent twice");
    give(&mut phone, &[0xcd]);
    let second = registered(&mut phone, 40);
    assert_eq!(second.len(), 1, "{second:?}");
    assert_eq!(second[0]["params"]["token"], "cd");
    Ok(())
}

#[test]
fn a_refusal_is_shown_and_not_counted_as_given_and_is_tried_again_on_the_next_link_up() -> Check {
    let (mut phone, list) = joined("refused")?;
    give(&mut phone, &[0xde, 0xad]);
    let first = registered(&mut phone, 40);
    assert_eq!(first.len(), 1, "{first:?}");
    let said = phone
        .runtime
        .state
        .local
        .get::<Hosts>(None)
        .ok_or("no hosts")?;
    let said = said.said.clone().unwrap_or_default();
    assert_eq!(
        said,
        "a host refused the push registration: the server refused: no longer paired (-32602)"
    );
    assert!(
        registered(&mut phone, 40).is_empty(),
        "a refusal is not retried at once"
    );
    let given = edit(&mut phone.runtime.state, |state| {
        state.given.get(&list[0].key).cloned()
    });
    assert_eq!(given, Some(None), "a refused token was counted as given");
    phone.join(ALLOWED)?;
    phone.until("the host answers again", |model| {
        matches!(model.wire.link, Link::Up { .. })
    })?;
    let again = registered(&mut phone, 40);
    assert_eq!(again.len(), 1, "the next link-up tries again: {again:?}");
    Ok(())
}

#[test]
fn forgetting_a_host_clears_what_it_was_given_and_a_tap_waiting_on_it() -> Check {
    let (mut phone, list) = joined("forget")?;
    give(&mut phone, &[0x01]);
    assert_eq!(registered(&mut phone, 40).len(), 1);
    let given = edit(&mut phone.runtime.state, |state| state.given.len());
    assert_eq!(given, Some(1), "the host's yes was not kept");
    phone.runtime.update(|win, _| hosts::forget(win, "forge"));
    let after = edit(&mut phone.runtime.state, |state| {
        state.given.contains_key(&list[0].key)
    });
    assert_eq!(after, Some(false));
    let last = loop {
        let frame = phone.heard.recv_timeout(Duration::from_secs(10));
        let frame = frame.map_err(|_| "the host was not told to forget the phone")?;
        if frame["method"] == "_yi/push_forget" {
            break frame;
        }
    };
    assert_eq!(last["params"], serde_json::json!({}));
    Ok(())
}

fn tap_for(phone: &mut Phone, host: &str, session: &str) {
    let link = format!("yi://session/{host}/{session}");
    phone.runtime.update(move |win, _| open(win, &link));
}

fn list_the_session(phone: &mut Phone) -> Check {
    let place = thread_list::thing(Kind::Place, "$PROJECT").ok_or("no place")?;
    let new = Run::new(NEW).on(place);
    dispatch(&mut phone.runtime.state, Msg::Command(Route::Wire, new));
    phone.until("the session is listed", |m| {
        m.wire.threads.contains_key(&ThreadId::new(SESSION))
    })
}

#[test]
fn a_tapped_push_shows_its_session_and_a_wrong_one_says_why() -> Check {
    let (mut phone, _) = joined("tap")?;
    list_the_session(&mut phone)?;
    assert!(phone.rect("narrow.back").is_err(), "the list shows");

    tap_for(&mut phone, "attic-gone", "s_41");
    phone.frame();
    let hosts = phone
        .runtime
        .state
        .local
        .get::<Hosts>(None)
        .ok_or("no hosts")?;
    assert_eq!(hosts.screen, Screen::List);
    assert_eq!(
        hosts.said.as_deref(),
        Some("this device is not paired with attic-gone")
    );

    tap_for(&mut phone, "forge", SESSION);
    phone.frame();
    phone.rect("narrow.back")?;
    let hub = phone.runtime.state.hub.try_borrow()?;
    assert_eq!(
        shown::thread(&hub, crate::root::MAIN).map(|t| t.id.as_str()),
        Some(SESSION)
    );
    Ok(())
}

#[test]
fn a_tap_does_nothing_while_the_app_is_locked_and_lands_once_it_is_unlocked() -> Check {
    let (mut phone, _) = joined("held")?;
    list_the_session(&mut phone)?;
    // Locked first: an open app only shuts when it comes back after the grace.
    phone.away();
    give(&mut phone, &[0x07]);
    tap_for(&mut phone, "forge", SESSION);
    assert!(
        registered(&mut phone, 40).is_empty(),
        "a registration went out while locked"
    );
    assert!(
        phone.rect("narrow.back").is_err(),
        "a locked app opened a session"
    );
    phone.answer(Ok(()))?;
    phone.frame();
    phone.rect("narrow.back")?;
    let sent = registered(&mut phone, 40);
    assert_eq!(
        sent.len(),
        1,
        "the registration waited and then went: {sent:?}"
    );
    Ok(())
}

#[test]
fn a_tap_for_another_paired_host_joins_it_and_then_shows_the_session() -> Check {
    let (mut phone, _) = joined("cross")?;
    tap_for(&mut phone, "attic", SESSION);
    phone.frame();
    let at = phone
        .runtime
        .state
        .local
        .get::<Hosts>(None)
        .ok_or("no hosts")?;
    assert_eq!(
        at.joined.as_deref(),
        Some("attic"),
        "the host was not joined"
    );
    assert!(
        phone.rect("narrow.back").is_err(),
        "shown before the host's link was up"
    );
    phone.join(ALLOWED)?;
    phone.until("attic answers", |model| {
        matches!(model.wire.link, Link::Up { .. })
    })?;
    phone.frame();
    phone.rect("narrow.back")?;
    Ok(())
}

#[test]
fn joining_another_host_by_hand_drops_a_tap_so_its_session_never_opens_there() -> Check {
    let (mut phone, _) = joined("hand")?;
    tap_for(&mut phone, "attic", SESSION);
    phone.frame();
    let at = phone
        .runtime
        .state
        .local
        .get::<Hosts>(None)
        .ok_or("no hosts")?;
    assert_eq!(at.joined.as_deref(), Some("attic"));
    phone.runtime.update(|win, _| hosts::pick(win, "forge"));
    phone.join(ALLOWED)?;
    phone.until("forge answers", |model| {
        matches!(model.wire.link, Link::Up { .. })
    })?;
    for _ in 0..10 {
        phone.frame();
    }
    assert!(
        phone.rect("narrow.back").is_err(),
        "attic's session opened on forge"
    );
    assert!(edit(&mut phone.runtime.state, |state| state.wanted.is_none()) == Some(true));
    Ok(())
}

#[test]
fn a_timeout_is_worded_as_one_and_a_refusal_as_a_refusal() {
    let server = Refusal::Server {
        code: -32602,
        message: "no longer paired".to_owned(),
    };
    assert_eq!(
        failed(&server),
        "a host refused the push registration: the server refused: no longer paired (-32602)"
    );
    assert_eq!(
        failed(&Refusal::TimedOut),
        "the host did not answer the push registration in time"
    );
    assert_eq!(
        failed(&Refusal::Lost),
        "the push registration got no answer: the connection closed before the answer came"
    );
}

#[test]
fn a_tap_on_a_finished_turns_notice_waits_for_the_lock_and_shows_its_session() -> Check {
    let (mut phone, _) = joined("finished")?;
    list_the_session(&mut phone)?;
    phone.away();
    opened(&mut phone.runtime.state, SESSION);
    phone.frame();
    assert!(
        phone.rect("narrow.back").is_err(),
        "a locked app opened a session"
    );
    phone.answer(Ok(()))?;
    phone.frame();
    phone.rect("narrow.back")?;
    Ok(())
}

/// Dies with a tap lost when it comes before the host has listed its sessions, as when the notice
/// starts the app; or kept for a session the host does not have.
#[test]
fn a_tap_before_the_sessions_are_listed_waits_for_them() -> Check {
    let (mut phone, _) = joined("early")?;
    let wire = |phone: &mut Phone, set: &dyn Fn(&mut yd_core::reduce::state::Wire)| -> Check {
        set(&mut phone.runtime.state.hub.try_borrow_mut()?.model.wire);
        Ok(())
    };
    list_the_session(&mut phone)?;
    let mut held = Default::default();
    {
        let mut hub = phone.runtime.state.hub.try_borrow_mut()?;
        std::mem::swap(&mut held, &mut hub.model.wire.threads);
        hub.model.wire.listed = false;
    }
    opened(&mut phone.runtime.state, SESSION);
    phone.frame();
    assert!(
        phone.rect("narrow.back").is_err(),
        "no session is known yet"
    );
    wire(&mut phone, &|wire| {
        (wire.threads, wire.listed) = (held.clone(), true);
    })?;
    phone.frame();
    phone.rect("narrow.back")?;
    opened(&mut phone.runtime.state, "gone");
    phone.frame();
    let left = edit(&mut phone.runtime.state, |state| state.finished.clone());
    assert_eq!(left, Some(None), "a session the host does not have");
    Ok(())
}

#[test]
fn the_system_is_asked_for_a_sound_once_words_are_sent() -> Check {
    let (mut phone, _) = joined("sound")?;
    list_the_session(&mut phone)?;
    phone.frame();
    let asked = |phone: &mut Phone| edit(&mut phone.runtime.state, |state| state.sounded);
    assert_eq!(asked(&mut phone), Some(false), "before anything was sent");
    let thread = thread_list::thing(Kind::Thread, SESSION).ok_or("no thread")?;
    let mut prompt = Run::new(PROMPT).on(thread);
    prompt.text = Some("fix it".to_owned());
    let prompt = Msg::Command(Route::Wire, prompt);
    dispatch(&mut phone.runtime.state, prompt);
    phone.frame();
    assert_eq!(asked(&mut phone), Some(true));
    Ok(())
}
