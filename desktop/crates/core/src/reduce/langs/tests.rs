//! What a person reading and typing would notice if language help broke, over the real reducer.

use std::error::Error;

use serde_json::{Value as Json, json};

use super::*;
use crate::address::uri::Address;
use crate::command::table::Route;
use crate::kind::Kind;
use crate::msg::{Effect, Msg, step};
use crate::reduce::drafts::stand_in::Host;
use crate::reduce::searches::Finder;
use crate::wire::event::{Down, WireEvent};

type Check = Result<(), Box<dyn Error>>;

const PATH: &str = "src/café.rs";
/// `é` is two bytes and one UTF-16 unit, `🦀` four and two: a column that counts either is off.
const TEXT: &str = "let é = \"🦀\"; let b = c;\nb.\n";

struct Desk {
    model: Model,
    host: Host,
    id: DraftId,
    now: u64,
    /// The methods sent, in order.
    sent: Vec<String>,
}

impl Desk {
    fn open(finds: impl FnOnce(&mut Host)) -> Desk {
        let mut model = Model::default();
        model.wire.link = Link::Up {
            server: "1".to_owned(),
            since: Millis(1),
            latency: None,
        };
        let id = DraftId {
            thread: ThreadId::new("s"),
            path: format!("/work/{PATH}"),
        };
        let mut host = Host::on(&id, PATH, TEXT);
        host.finds.insert("diagnostics", json!([]));
        host.finds.insert("hints", json!([]));
        host.finds.insert("servers", json!([]));
        finds(&mut host);
        let mut desk = Desk {
            model,
            host,
            id,
            now: 1_000,
            sent: Vec::new(),
        };
        let root = LangMsg::Root(ThreadId::new("s"), "/work".to_owned());
        desk.tell(Msg::Lang(root));
        desk.tell(Msg::Draft(DraftMsg::Act(desk.id.clone(), DraftAct::Open)));
        desk.pass(100);
        desk.act(LangAct::Look(TEXT.to_owned()));
        desk.pass(100);
        desk
    }

    fn tell(&mut self, msg: Msg) {
        let mut effects = step(&mut self.model, msg);
        for effect in &effects {
            if let Effect::Wire(request) = effect {
                let line: Json = serde_json::from_str(&request.line).unwrap_or_default();
                self.sent
                    .push(line["method"].as_str().unwrap_or_default().to_owned());
            }
        }
        effects.retain(|effect| matches!(effect, Effect::Wire(_)));
        self.host.answer(&mut self.model, effects);
    }

    fn act(&mut self, act: LangAct) {
        self.tell(Msg::Lang(LangMsg::Act(self.id.clone(), act)));
    }

    /// Lets time go by, as a window's poll tells it.
    fn pass(&mut self, ms: u64) {
        for _ in 0..ms.div_ceil(50) {
            self.now += 50;
            let now = Millis(self.now);
            if self.model.wire.langs_due(now) == Some(Millis(0)) {
                self.tell(Msg::Lang(LangMsg::Now(now)));
            }
            if self.model.wire.drafts_due(now) == Some(Millis(0)) {
                self.tell(Msg::Draft(DraftMsg::Now(now)));
            }
        }
    }

    /// A key: the draft and language help are both told of the text, as the editor does.
    fn types(&mut self, text: &str, caret: usize) {
        let typed = DraftAct::Type(text.to_owned());
        self.tell(Msg::Draft(DraftMsg::Act(self.id.clone(), typed)));
        self.act(LangAct::Typed(text.to_owned(), caret));
    }

    fn run(&mut self, command: crate::ids::CommandId, at: Address) {
        let run = Run::new(command).on(Target::Thing(at));
        self.tell(Msg::Command(Route::Wire, run));
        self.pass(50);
    }

    fn row(&self, id: &str) -> Option<&Row> {
        self.model.tables.get(LSP)?.find(&RowId::new(id))
    }

    fn draft(&self) -> &str {
        self.model
            .wire
            .drafts
            .get(&self.id)
            .map_or("", |draft| &draft.text)
    }
}

fn span(line: u32, col: u32, end: u32) -> Json {
    json!({"line": line, "col": col, "endLine": line, "endCol": end})
}

fn at(line: u32, col: u32) -> Result<Address, Box<dyn Error>> {
    Ok(Address::new(Kind::Lines, PATH)?.part(format!("L{line}:C{col}")))
}

#[test]
fn a_problem_keeps_its_place_as_the_line_before_it_is_typed_into() -> Check {
    let mut desk = Desk::open(|host| {
        let problem = json!({"at": span(1, 22, 23), "text": "no c", "kind": "error"});
        host.finds.insert("diagnostics", json!([problem]));
        let server = json!({"text": "rust-analyzer", "kind": "ready", "detail": "Rust"});
        host.finds.insert("servers", json!([server]));
    });
    let row = desk
        .row(&format!("problem:{PATH}:1:0"))
        .ok_or("no problem")?;
    assert_eq!(
        (row.words("col"), row.words("message")),
        (Some("22"), Some("no c"))
    );
    assert!(
        desk.row("server:rust-analyzer").is_some(),
        "its server is listed"
    );
    // Before the server has said anything about the new text.
    desk.host.finds.remove("diagnostics");
    desk.types(&format!("// ü\n{TEXT}"), 5);
    assert!(desk.row(&format!("problem:{PATH}:1:0")).is_none());
    let row = desk.row(&format!("problem:{PATH}:2:0")).ok_or("lost")?;
    assert_eq!(row.words("col"), Some("22"));
    Ok(())
}

#[test]
fn the_words_typed_are_sent_before_the_question_about_them() -> Check {
    let mut desk = Desk::open(|host| {
        host.finds
            .insert("completion", json!([{"text": "clone"}, {"text": "cmp"}]));
    });
    desk.sent.clear();
    let text = TEXT.replace("b.", "b.c");
    let caret = text.len() - 1;
    desk.types(&text, caret);
    desk.pass(50);
    assert_eq!(
        desk.sent,
        ["_yi/draft", "_yi/lsp"],
        "in this order, at once"
    );
    let help = desk.model.wire.langs.get(&desk.id).ok_or("no help")?;
    let rows: Vec<&str> = help
        .offer()
        .ok_or("no list")?
        .rows()
        .map(|row| &*row.text)
        .collect();
    assert_eq!(rows, ["clone", "cmp"]);
    Ok(())
}

#[test]
fn taking_a_completion_hands_the_editor_its_text_and_caret_once() -> Check {
    let mut desk = Desk::open(|host| {
        let edit = json!({"path": PATH, "at": span(2, 3, 4), "put": "clone()"});
        host.finds
            .insert("completion", json!([{"text": "clone", "edits": [edit]}]));
    });
    let text = TEXT.replace("b.", "b.c");
    desk.types(&text, text.len() - 1);
    desk.pass(50);
    desk.act(LangAct::Take(None));
    assert_eq!(
        desk.model.wire.lang_put(&desk.id),
        None,
        "nothing was chosen"
    );
    desk.types(TEXT, TEXT.len() - 1);
    desk.types(&text, text.len() - 1);
    desk.pass(50);
    desk.act(LangAct::Take(Some(0)));
    let want = TEXT.replace("b.", "b.clone()");
    let caret = want.len() - 1;
    assert_eq!(desk.model.wire.lang_put(&desk.id), Some((want, caret)));
    assert_eq!(desk.model.wire.lang_put(&desk.id), None);
    Ok(())
}

#[test]
fn a_fix_in_a_row_changes_the_draft_and_nothing_on_disk() -> Check {
    let mut desk = Desk::open(|host| {
        let edit = json!({"path": PATH, "at": span(1, 22, 23), "put": "é"});
        host.finds
            .insert("codeActions", json!([{"text": "Use é", "edits": [edit]}]));
    });
    desk.run(lsp::FIXES, at(1, 22)?);
    let fix = format!("fix:{PATH}:1:0");
    assert_eq!(
        desk.row(&fix).and_then(|row| row.words("title")),
        Some("Use é")
    );
    desk.run(lsp::APPLY_FIX, Address::new(Kind::Problem, fix.as_str())?);
    let want = TEXT.replace("= c;", "= é;");
    assert_eq!(desk.draft(), want);
    assert_eq!(desk.host.disk, TEXT, "it is saved by the person");
    let draft = desk.model.wire.drafts.get(&desk.id).ok_or("no draft")?;
    assert!(draft.own, "it is the person's to undo");
    assert!(desk.row(&fix).is_none(), "the fix is spent");
    assert_eq!(
        desk.model.wire.lang_put(&desk.id).map(|(text, _)| text),
        Some(want)
    );
    Ok(())
}

#[test]
fn a_rename_past_this_file_waits_to_be_looked_at_and_is_never_sent_twice() -> Check {
    let mut desk = Desk::open(|host| {
        let here = json!({"path": PATH, "at": span(1, 18, 19), "put": "z"});
        let there = json!({"path": "src/other.rs", "at": span(4, 1, 2), "put": "z"});
        let file = |path: &str| {
            let range = json!({"at": 22, "cut": 1, "put": "z"});
            json!({"path": path, "hash": "h",
                "hits": [{"line": 1, "at": 0, "text": TEXT, "ranges": [range]}]})
        };
        let item = json!({"text": "z", "edits": [here, there],
            "files": [file(PATH), file("src/other.rs")]});
        host.finds.insert("rename", json!([item]));
    });
    desk.act(LangAct::Renames(0));
    desk.act(LangAct::Ask(Ask::Rename("z".to_owned()), 0));
    desk.pass(50);
    assert_eq!(desk.draft(), TEXT, "no file is changed by halves");
    desk.act(LangAct::Make { back: false });
    desk.act(LangAct::Make { back: false });
    let sent = desk.sent.iter().filter(|method| *method == "_yi/edits");
    assert_eq!(sent.count(), 1);
    let at = Millis(desk.now + 20 * crate::reduce::step::DEADLINE.0);
    desk.tell(Msg::Wire(WireEvent::Poll { at }));
    let help = desk.model.wire.langs.get(&desk.id).ok_or("no help")?;
    assert!(
        help.change().is_some_and(Finder::changing),
        "it is waited for"
    );
    desk.tell(Msg::Wire(WireEvent::Down {
        at: Millis(desk.now),
        why: Down::Closed("gone".to_owned()),
    }));
    desk.act(LangAct::Make { back: false });
    let help = desk.model.wire.langs.get(&desk.id).ok_or("no help")?;
    let said = help.change().and_then(|change| change.said());
    let said = said.ok_or("nothing is said of it")?;
    assert!(
        said.failed && said.text.starts_with("No answer came."),
        "{said:?}"
    );
    Ok(())
}

/// Dies with a format or a restart pressed without a connection made once it is back, or with no
/// word on it, here or from a phone.
#[test]
fn a_format_pressed_without_a_connection_is_not_made_later() -> Check {
    for (far, server) in [(None, true), (Some("studio"), true), (None, false)] {
        without_a_connection(far, server)?;
    }
    Ok(())
}

fn without_a_connection(far: Option<&str>, server: bool) -> Check {
    let mut desk = Desk::open(|_| {});
    desk.model.wire.far = far.map(str::to_owned);
    desk.tell(Msg::Wire(WireEvent::Down {
        at: Millis(desk.now),
        why: Down::Closed("gone".to_owned()),
    }));
    desk.sent.clear();
    if server {
        let server = Address::new(Kind::LanguageServer, "server:rust-analyzer")?;
        desk.run(lsp::RESTART, server);
    } else {
        desk.act(LangAct::Ask(Ask::Format(None), 0));
    }
    let help = desk.model.wire.langs.get(&desk.id).ok_or("no help")?;
    assert_eq!(help.note(), Some("Not connected, so nothing was changed."));
    assert!(
        !desk.sent.iter().any(|method| method == "_yi/lsp"),
        "{:?}",
        desk.sent
    );
    desk.model.wire.link = Link::Up {
        server: "1".to_owned(),
        since: Millis(desk.now),
        latency: None,
    };
    let mut out = Vec::new();
    let now = Millis(desk.now);
    desk.model.wire.look_langs(None, now, &mut out);
    let sent: Vec<_> = out.iter().map(|one| one.line.as_str()).collect();
    assert!(
        sent.iter().any(|line| line.contains("diagnostics")),
        "{sent:?}"
    );
    let asked = |what: &str| sent.iter().any(|line| line.contains(what));
    assert!(!asked("format") && !asked("restart"), "{sent:?}");
    Ok(())
}

/// Dies with a rename over several files that undo in the open one does not take back.
#[test]
fn a_rename_made_in_every_file_is_the_persons_own_edit_in_the_open_one() -> Check {
    let made = TEXT.replace("= c;", "= z;");
    let mut desk = Desk::open(|host| {
        let at = TEXT.find("c;").unwrap_or_default();
        let edit = json!({"id": "0", "at": at, "cut": 1, "put": "c"});
        let hash = yi_types::draft::hash(TEXT.replace("= c;", "= z;").as_bytes());
        let undo = json!({"path": PATH, "hash": hash, "edits": [edit]});
        let file = json!({"path": PATH, "state": "made", "edits": 1});
        host.finds
            .insert("edits", json!({"files": [file], "undo": [undo]}));
        let range = json!({"at": at, "cut": 1, "put": "z"});
        let hit = json!({"line": 1, "at": 0, "text": TEXT, "ranges": [range]});
        let item = json!({"text": "z", "files": [{"path": PATH, "hash": "h", "hits": [hit]}]});
        host.finds.insert("rename", json!([item]));
    });
    desk.act(LangAct::Renames(0));
    desk.act(LangAct::Ask(Ask::Rename("z".to_owned()), 0));
    desk.pass(50);
    desk.host.text.clone_from(&made);
    desk.act(LangAct::Make { back: false });
    let draft = desk.model.wire.drafts.get(&desk.id).ok_or("no draft")?;
    assert_eq!((&*draft.text, draft.own), (&*made, true));
    Ok(())
}

#[test]
fn references_and_the_definition_come_as_rows_for_the_place_asked_about() -> Check {
    let mut desk = Desk::open(|host| {
        let place = json!({"path": "src/other.rs", "at": span(7, 5, 6), "text": "let b = 1;"});
        host.finds.insert("references", json!([place]));
        host.finds.insert("definition", json!([place]));
        host.finds.insert("hover", json!([{"text": "let b: i32"}]));
    });
    for (command, id) in [
        (lsp::REFERENCES, format!("ref:{PATH}:1:18:0")),
        (lsp::DEFINITION, format!("def:{PATH}:1:18")),
        (lsp::HOVER, format!("hover:{PATH}:1:18")),
    ] {
        desk.run(command, at(1, 18)?);
        assert!(desk.row(&id).is_some(), "{command:?} made no row {id}");
    }
    assert_eq!(
        desk.host.code_asks.last().map(String::as_str),
        Some("hover 1:18 src/café.rs")
    );
    let failed = format!("L2 {PATH} tests::Cut:C9");
    desk.run(
        lsp::REFERENCES,
        Address::new(Kind::Lines, PATH)?.part(failed),
    );
    let id = format!("ref:{PATH}:2:1:0");
    assert!(desk.row(&id).is_some(), "the line a test failed at");
    let row = desk.row(&format!("def:{PATH}:1:18")).ok_or("gone")?;
    assert_eq!(
        (row.words("path"), row.words("line")),
        (Some("src/other.rs"), Some("7"))
    );
    Ok(())
}

/// Dies with references that never come because the pointer crossed a warning on its way.
#[test]
fn looking_at_a_warning_does_not_lose_the_references_waited_for() -> Check {
    let mut desk = Desk::open(|_| {});
    desk.run(lsp::REFERENCES, at(1, 18)?);
    desk.run(lsp::HOVER, at(1, 5)?);
    desk.run(lsp::FIXES, at(1, 5)?);
    assert_eq!(
        desk.host
            .code_asks
            .iter()
            .filter(|ask| ask.starts_with("codeActions"))
            .count(),
        0
    );
    let cancels = desk.sent.iter().filter(|sent| *sent == "_yi/lsp_cancel");
    assert_eq!(cancels.count(), 0);
    Ok(())
}

/// Dies with a list of references beside the file emptied by a key typed into the file.
#[test]
fn typing_ends_no_question_whose_answer_is_shown_beside_the_file() -> Check {
    let mut desk = Desk::open(|_| {});
    desk.run(lsp::REFERENCES, at(1, 4)?);
    desk.types(&format!("é{TEXT}"), 2);
    let place = json!({"path": PATH, "at": span(2, 5, 6), "text": "c"});
    desk.host.late(&mut desk.model, &json!([place]).to_string());
    assert!(desk.row(&format!("ref:{PATH}:1:4:0")).is_some());
    Ok(())
}

#[test]
fn references_say_when_there_are_none_and_how_many_were_left_out() -> Check {
    let mut desk = Desk::open(|host| {
        host.finds.insert("references", json!([]));
    });
    let said = format!("ref:{PATH}:1:18:said");
    desk.run(lsp::REFERENCES, at(1, 18)?);
    let words = desk.row(&said).and_then(|row| row.words("said"));
    assert_eq!(words, Some("No references found."));
    let place = json!({"path": "src/other.rs", "at": span(7, 5, 6), "text": "b"});
    let many = json!({"items": [place], "total": 731});
    desk.host.finds.insert("references", many);
    desk.run(lsp::REFERENCES, at(1, 18)?);
    let words = desk.row(&said).and_then(|row| row.words("said"));
    assert_eq!(words, Some("[…] 1 of 731 references shown (limit 1)"));
    Ok(())
}

#[test]
fn a_server_of_the_list_is_restarted_by_name_and_the_list_asked_again() -> Check {
    let mut desk = Desk::open(|host| {
        host.finds.insert("restart", json!([]));
    });
    let server = Address::new(Kind::LanguageServer, "server:rust-analyzer")?;
    desk.host.code_asks.clear();
    desk.run(lsp::RESTART, server);
    assert_eq!(desk.host.code_asks, ["restart", "servers"]);
    Ok(())
}

/// Dies with an app that asks an older Yi the same thing once a second for ever.
#[test]
fn a_host_without_the_verb_is_told_of_once_and_left_alone() -> Check {
    let mut desk = Desk::open(|host| host.finds.clear());
    assert!(!desk.host.code_asks.is_empty(), "it is asked at first");
    let refused = |id: u64| json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "no such method"}});
    for id in 1..20 {
        desk.tell(Msg::Wire(WireEvent::Line(refused(id).to_string())));
    }
    desk.host.code_asks.clear();
    desk.pass(5_000);
    assert_eq!(desk.host.code_asks, [""; 0], "it is not asked again");
    let help = desk.model.wire.langs.get(&desk.id).ok_or("no help")?;
    let note = "This host is older and has no language help. Update Yi there.";
    assert_eq!(help.note(), Some(note));
    let status = desk
        .model
        .tables
        .get(LSP)
        .map(crate::feed::Table::status)
        .cloned();
    assert_eq!(status, Some(FeedStatus::Error(note.to_owned())));
    Ok(())
}

#[test]
fn the_most_files_kept_forget_the_one_looked_at_longest_ago() {
    let mut desk = Desk::open(|_| {});
    for nth in 1..KEPT {
        let id = DraftId {
            path: format!("/work/{nth}.rs"),
            ..desk.id.clone()
        };
        desk.tell(Msg::Lang(LangMsg::Act(id, LangAct::Look(String::new()))));
    }
    assert!(
        desk.model.wire.langs.get(&desk.id).is_some(),
        "sixteen are kept"
    );
    let id = DraftId {
        path: "/work/one-more.rs".to_owned(),
        ..desk.id.clone()
    };
    desk.tell(Msg::Lang(LangMsg::Act(id, LangAct::Look(String::new()))));
    assert!(desk.model.wire.langs.get(&desk.id).is_none());
}

/// Dies with another app's line gone from the draft, from this app and from the host: an answer
/// for a file off screen was judged by the words it had when its pane was left.
#[test]
fn an_answer_for_a_file_off_screen_goes_into_the_words_it_has_now() -> Check {
    const THEIRS: &str = "// é theirs\n";
    let typed = TEXT.replace("b.", "b.c");
    let edit = |at: Json, put: &str| json!({"path": PATH, "at": at, "put": put});
    let name = TEXT.find('b').ok_or("no b")?;
    let taken = typed.replace("b.c", "b.clone()");
    let (rename, format) = (Ask::Rename("née".to_owned()), Ask::Format(None));
    let main = edit(span(2, 3, 4), "clone()");
    let import = edit(span(1, 1, 1), "use é;\n");
    let whole = |edit: Json| json!([{"text": "x", "edits": [edit]}]);
    let cases = [
        (
            "format",
            vec![LangAct::Ask(format, 0)],
            whole(edit(span(1, 1, 1), "// neat\n")),
            [TEXT.to_owned(), format!("// neat\n{TEXT}")],
        ),
        (
            "rename",
            vec![LangAct::Renames(name), LangAct::Ask(rename, name)],
            whole(edit(span(1, 18, 19), "née")),
            [TEXT.to_owned(), TEXT.replacen("let b", "let née", 1)],
        ),
        (
            "fix",
            vec![LangAct::Ask(Ask::Fix("7".to_owned()), 0)],
            whole(edit(span(1, 22, 23), "é")),
            [TEXT.to_owned(), TEXT.replace("= c;", "= é;")],
        ),
        (
            "import",
            vec![
                LangAct::Typed(typed.clone(), typed.len() - 1),
                LangAct::Choose { back: false },
                LangAct::Take(None),
            ],
            json!([{"text": "clone", "edits": [main, import]}]),
            [taken.clone(), format!("use é;\n{taken}")],
        ),
        (
            "completion",
            vec![LangAct::Typed(typed.clone(), typed.len() - 1)],
            json!([{"text": "clone", "edits": [main]}]),
            [typed.clone(), taken.clone()],
        ),
    ];
    for (what, acts, items, may) in cases {
        for order in ["TAB", "TBA", "ATB", "ABT", "BTA", "BAT"] {
            let mut desk = Desk::open(|host| {
                if what == "import" {
                    let item = json!({"text": "clone", "id": "7", "edits": [main]});
                    host.finds.insert("completion", json!([item]));
                }
            });
            for act in acts.clone() {
                if let LangAct::Typed(text, caret) = act {
                    desk.types(&text, caret);
                    desk.pass(50);
                    continue;
                }
                desk.act(act);
            }
            desk.pass(700);
            for event in order.chars() {
                match event {
                    'T' => {
                        desk.host.text.insert_str(0, THEIRS);
                        let disk = desk.host.disk.clone();
                        desk.host.yi_writes(&mut desk.model, &disk);
                    }
                    'A' => desk.host.late(&mut desk.model, &items.to_string()),
                    // A list is taken from in a pane, whose editor tells its caret too.
                    _ if what == "completion" => {
                        let text = desk.draft().to_owned();
                        desk.act(LangAct::Typed(text.clone(), text.len() - 1));
                    }
                    _ => desk.act(LangAct::Look(desk.draft().to_owned())),
                }
                desk.pass(500);
            }
            if what == "completion" {
                desk.act(LangAct::Take(Some(0)));
                desk.pass(500);
            }
            let here = format!("{what}, {order}");
            assert_eq!(desk.draft(), desk.host.text, "{here}");
            assert_eq!(desk.draft().matches(THEIRS).count(), 1, "{here}");
            let own = desk.draft().replacen(THEIRS, "", 1);
            assert!(may.contains(&own), "{here}: {own}");
            if order.find('A') < order.find('T') {
                assert_eq!(own, may[1], "{here}: it came first");
            }
        }
    }
    Ok(())
}
