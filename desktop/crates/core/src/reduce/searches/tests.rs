use serde_json::{Value, json};

use super::{Query, SearchAct, SearchMsg, stand_in};
use crate::ids::{Millis, ThreadId};
use crate::model::Model;
use crate::msg::{Effect, Msg, step};
use crate::wire::event::{Down, WireEvent};

type Check = Result<(), Box<dyn std::error::Error>>;
type Asks = Result<Vec<Value>, Box<dyn std::error::Error>>;

fn asks(effects: &[Effect]) -> Asks {
    let mut asks = Vec::new();
    for effect in effects {
        if let Effect::Wire(request) = effect {
            let line: Value = serde_json::from_str(&request.line)?;
            if line["method"] == "_yi/search" || line["method"] == "_yi/edits" {
                asks.push(line);
            }
        }
    }
    Ok(asks)
}

struct App(Model);

impl App {
    fn up(at: u64) -> App {
        let mut app = App(Model::default());
        app.0.wire.searches.app = "a".to_owned();
        app.link(at);
        app
    }

    fn link(&mut self, at: u64) -> Vec<Effect> {
        let up = WireEvent::Up {
            at: Millis(at),
            server: "1".to_owned(),
            latency: None,
        };
        step(&mut self.0, Msg::Wire(up))
    }

    fn act(&mut self, act: SearchAct) -> Vec<Effect> {
        let act = SearchMsg::Act(ThreadId::new("s"), act);
        step(&mut self.0, Msg::Search(act))
    }

    fn wait(&mut self, at: u64) -> Vec<Effect> {
        step(&mut self.0, Msg::Search(SearchMsg::Now(Millis(at))))
    }

    fn line(&mut self, line: &Value) -> Vec<Effect> {
        step(&mut self.0, Msg::Wire(WireEvent::Line(line.to_string())))
    }

    fn finder(&self) -> Result<&super::Finder, &'static str> {
        (self.0.wire.searches.get(&ThreadId::new("s"))).ok_or("no search")
    }
}

fn query(words: &str) -> Query {
    Query {
        query: words.to_owned(),
        ..Query::default()
    }
}

/// The search, replace and undo of the recorded exchange, over the app's own requests.
#[test]
fn a_search_is_replaced_and_put_back_as_the_server_was_recorded_saying() -> Check {
    let mut app = App::up(0);
    app.act(SearchAct::Want(Query {
        replace: Some("UPLOAD_LIMIT".to_owned()),
        ..query("LIMIT")
    }));
    app.wait(0);
    let sent = app.wait(150);
    assert_eq!(asks(&sent)?.len(), 1);
    stand_in::answer(&mut app.0, sent);
    let found = app.finder()?;
    assert_eq!((found.found().matches, found.found().files), (6, 4));
    app.act(SearchAct::Toggle("README.md".to_owned(), None));
    assert_eq!(app.finder()?.replaces().map(|count| count.matches), Some(5));

    let sent = app.act(SearchAct::Replace);
    let change = asks(&sent)?;
    assert_eq!(
        change[0]["params"]["keep"].as_array().map(Vec::len),
        Some(5)
    );
    stand_in::answer(&mut app.0, sent);
    let said = app.finder()?.said().ok_or("nothing said")?;
    assert_eq!(said.text, "Replaced 5 in 3 files");
    assert!(app.finder()?.replaces().is_none(), "not a second time");

    let sent = app.act(SearchAct::Undo);
    assert_eq!(asks(&sent)?.len(), 1);
    stand_in::answer(&mut app.0, sent);
    let said = app.finder()?.said().ok_or("nothing said")?;
    assert_eq!(said.text, "Put back 5 in 3 files");
    assert!(!app.finder()?.can_undo());
    Ok(())
}

#[test]
fn a_search_goes_once_the_typing_pauses_and_not_before() -> Check {
    let mut app = App::up(0);
    app.act(SearchAct::Want(query("L")));
    assert_eq!(app.0.wire.searches_due(Millis(0)), Some(Millis(0)));
    assert!(asks(&app.wait(0))?.is_empty());
    assert_eq!(app.0.wire.searches_due(Millis(0)), Some(Millis(150)));
    app.act(SearchAct::Want(query("LI")));
    assert!(asks(&app.wait(149))?.is_empty());
    assert!(asks(&app.wait(298))?.is_empty(), "the pause began again");
    let sent = asks(&app.wait(299))?;
    assert_eq!(sent[0]["params"]["query"], "LI");
    assert_eq!(sent[0]["params"]["app"], "a-s");
    assert_eq!(app.0.wire.searches_due(Millis(299)), None);

    app.act(SearchAct::Again);
    assert_eq!(asks(&app.wait(300))?.len(), 1, "Return waits for nothing");
    Ok(())
}

/// The next page is asked for as soon as one comes, and an answer to words since typed over
/// changes nothing.
#[test]
fn pages_follow_each_other_and_an_old_answer_is_dropped() -> Check {
    let mut app = App::up(0);
    app.act(SearchAct::Want(query("a")));
    app.wait(0);
    let first = asks(&app.wait(150))?;
    let hit = |path: &str| {
        json!({"path": path, "hash": "h", "hits": [
        {"line": 1, "at": 0, "text": "a", "ranges": [{"at": 0, "cut": 1}]}]})
    };
    let page = |id: &Value, path: &str, next: Value| json!({"jsonrpc": "2.0", "id": id, "result": {"files": [hit(path)], "next": next}});
    let after = json!({"path": "one", "line": 1, "seen": 1});
    let second = asks(&app.line(&page(&first[0]["id"], "one", after.clone())))?;
    assert_eq!(second[0]["params"]["after"]["path"], "one");

    app.act(SearchAct::Want(query("ab")));
    app.wait(200);
    app.wait(350);
    app.line(&page(&second[0]["id"], "two", Value::Null));
    let paths: Vec<&str> = (app.finder()?.files().iter())
        .map(|file| file.path.as_str())
        .collect();
    assert_eq!(
        paths,
        ["one"],
        "the page of the search typed over is not shown"
    );
    Ok(())
}

#[test]
fn a_dropped_connection_asks_the_search_again_and_never_the_change() -> Check {
    let mut app = App::up(0);
    app.act(SearchAct::Want(Query {
        replace: Some("UPLOAD_LIMIT".to_owned()),
        ..query("LIMIT")
    }));
    app.wait(0);
    let sent = app.wait(150);
    stand_in::answer(&mut app.0, sent);
    assert_eq!(asks(&app.act(SearchAct::Replace))?.len(), 1);
    let down = WireEvent::Down {
        at: Millis(1_000),
        why: Down::Closed("gone".to_owned()),
    };
    step(&mut app.0, Msg::Wire(down));
    let said = app.finder()?.said().ok_or("nothing said")?;
    assert!(said.failed && said.text.starts_with("The connection dropped"));
    assert!(asks(&app.act(SearchAct::Replace))?.is_empty(), "down");
    app.link(2_000);
    let sent = asks(&app.wait(4_000))?;
    let methods: Vec<&Value> = sent.iter().map(|ask| &ask["method"]).collect();
    assert_eq!(methods, ["_yi/search"]);
    Ok(())
}

/// Dies with a long replace given up at the deadline of any other ask, its undo with it.
#[test]
fn a_replace_is_waited_for_however_long_it_takes() -> Check {
    let mut app = App::up(0);
    app.act(SearchAct::Want(Query {
        replace: Some("UPLOAD_LIMIT".to_owned()),
        ..query("LIMIT")
    }));
    app.wait(0);
    let sent = app.wait(150);
    stand_in::answer(&mut app.0, sent);
    let sent = app.act(SearchAct::Replace);
    let at = Millis(crate::reduce::step::DEADLINE.0.saturating_mul(20));
    step(&mut app.0, Msg::Wire(WireEvent::Poll { at }));
    assert!(app.finder()?.changing());
    stand_in::answer(&mut app.0, sent);
    let said = app.finder()?.said().ok_or("nothing said")?;
    assert_eq!(said.text, "Replaced 5 in 3 files");
    assert!(app.finder()?.can_undo());
    Ok(())
}

/// An older server has no such verb: the app says what to do in plain words, and asks no more.
#[test]
fn an_older_server_is_named_in_plain_words() -> Check {
    let mut app = App::up(0);
    app.act(SearchAct::Want(query("a")));
    app.wait(0);
    let sent = asks(&app.wait(150))?;
    let refused = json!({"jsonrpc": "2.0", "id": sent[0]["id"],
        "error": {"code": -32601, "message": "unknown method _yi/search"}});
    assert!(asks(&app.line(&refused))?.is_empty());
    assert_eq!(
        app.finder()?.refused(),
        Some("This Yi is too old to search files. Update Yi there, then search again.")
    );
    assert_eq!(app.0.wire.searches_due(Millis(9_000)), None);
    assert!(
        app.0.wire.failures.is_empty(),
        "the pane says it, no notice"
    );
    Ok(())
}

/// A worker being swapped refuses before it starts: the search is asked again after a while,
/// and a replace says that nothing was changed.
#[test]
fn a_busy_worker_is_asked_again_and_its_replace_changed_nothing() -> Check {
    let mut app = App::up(0);
    app.act(SearchAct::Want(Query {
        replace: Some("UPLOAD_LIMIT".to_owned()),
        ..query("LIMIT")
    }));
    app.wait(0);
    let busy = |id: &Value| json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": "restarting"}});
    let sent = asks(&app.wait(150))?;
    app.line(&busy(&sent[0]["id"]));
    assert!(asks(&app.wait(1_000))?.is_empty());
    let sent = app.wait(2_200);
    assert_eq!(asks(&sent)?.len(), 1);
    stand_in::answer(&mut app.0, sent);
    let change = asks(&app.act(SearchAct::Replace))?;
    app.line(&busy(&change[0]["id"]));
    let said = app.finder()?.said().ok_or("nothing said")?;
    assert_eq!(said.text, super::RESTARTING);
    assert!(!app.finder()?.can_undo());
    Ok(())
}

/// Sixteen sessions' searches are kept, the seventeenth in place of the one looked at longest ago.
#[test]
fn a_seventeenth_session_takes_the_place_of_the_oldest() {
    let mut app = App::up(0);
    let kept = |app: &App| {
        let of = |at: usize| app.0.wire.searches.get(&ThreadId::new(at.to_string()));
        (0..=super::KEPT).filter(|at| of(*at).is_some()).count()
    };
    for at in 0..super::KEPT {
        let act = SearchAct::Want(query("a"));
        let act = SearchMsg::Act(ThreadId::new(at.to_string()), act);
        step(&mut app.0, Msg::Search(act));
    }
    assert_eq!(kept(&app), 16);
    let act = SearchMsg::Act(ThreadId::new("16"), SearchAct::Want(query("a")));
    step(&mut app.0, Msg::Search(act));
    assert_eq!(kept(&app), 16);
    assert!(app.0.wire.searches.get(&ThreadId::new("0")).is_none());
}
