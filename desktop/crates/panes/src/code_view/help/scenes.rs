//! Language help over the file being typed into, from the answers of a stand-in server.

use yd_core::feed::{FILES, FeedEvent};
use yd_core::ids::Millis;
use yd_core::msg::{Msg, step};
use yd_core::pane::PaneKind;
use yd_core::reduce::drafts::DraftMsg;
use yd_core::reduce::drafts::stand_in::Host;
use yd_core::reduce::langs::{Ask, LangAct, LangMsg};
use yd_core::row::Row;
use yd_ui::pane::{SCENE_PANE, Scene, Stage};
use yd_ui::theme::scale::phone;
use yd_ui::win::Hub;

use super::super::edit::scenes::{opened, shown_file};
use super::super::pane::scenes::FILE;
use super::{Fill, Shows};

/// The file: `é` is two bytes, and the crab two of the units a server counts in.
const TEXT: &str = "// Pago único 🦀 café\npub struct Bucket { left: u32 }\n\nimpl Bucket {\n    \
    pub fn take(&mut self, n: u32) -> bool {\n        self.left = self.left.saturating_sub(n);\n        \
    self.left > 0\n    }\n}\n\nfn upload(bucket: &mut Bucket) -> bool {\n    let néw = 3;\n    bucket.take(néw)\n}\n";

pub(in crate::code_view) const SCENES: &[Scene; 9] = &[
    scene("code/carded", carded),
    scene("code/renaming", |hub| {
        warned(hub);
        shows(hub, |shows| shows.fill = at("néw)").map(Fill::Rename));
    }),
    scene("code/outlined", outlined),
    scene("code/trust", trust),
    scene("code/changes", changes),
    scene("code/carded-phone", |hub| on_phone(hub, carded)),
    scene("code/outlined-phone", |hub| on_phone(hub, outlined)),
    scene("code/trust-phone", |hub| on_phone(hub, trust)),
    scene("code/changes-phone", |hub| on_phone(hub, changes)),
];

const fn scene(name: &'static str, setup: fn(&mut Hub)) -> Scene {
    Scene {
        name,
        stage: Stage::Pane(PaneKind::Code),
        setup,
    }
}

fn on_phone(hub: &mut Hub, setup: fn(&mut Hub)) {
    setup(hub);
    hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
}

/// The first byte of the last `word` in [`TEXT`].
fn at(word: &str) -> Option<usize> {
    TEXT.rfind(word)
}

fn shows(hub: &mut Hub, change: impl FnOnce(&mut Shows)) {
    if let Some(shows) = hub.panes.get_mut::<Shows>(Some(SCENE_PANE)) {
        change(shows);
    }
}

fn acts(hub: &mut Hub, act: LangAct) {
    step(&mut hub.model, Msg::Lang(LangMsg::Act(shown_file(), act)));
}

/// Lets a second go by, the server answering what is asked meanwhile.
fn answered(hub: &mut Hub, host: &mut Host) {
    let began = hub.model.wire.langs.now.max(hub.model.now).0;
    for later in [200, 400, 600, 800, 1_000] {
        let now = Millis(began.saturating_add(later));
        let mut effects = step(&mut hub.model, Msg::Draft(DraftMsg::Now(now)));
        effects.extend(step(&mut hub.model, Msg::Lang(LangMsg::Now(now))));
        host.answer(&mut hub.model, effects);
    }
}

pub(in crate::code_view) fn shown(hub: &mut Hub, says: &str) -> Host {
    let mut host = opened(hub, TEXT);
    let row = Row::new(format!("file:{FILE}")).text("text", TEXT);
    step(&mut hub.model, Msg::Feed(FILES, FeedEvent::Upsert(row)));
    host.find("diagnostics", says);
    host.find("hints", says);
    let server = r#"{"text":"rust-analyzer","detail":"Rust","kind":"ready","docs":"running"}"#;
    host.find("servers", &format!("[{server}]"));
    acts(hub, LangAct::Look(TEXT.to_owned()));
    answered(hub, &mut host);
    host
}

/// A problem's line, the columns it is about and how grave it is.
type Wrong = (usize, (usize, usize), &'static str);

/// Two problems in the text of now, one of them on the line of another mark.
pub(in crate::code_view) fn wrong(hub: &mut Hub, host: &mut Host, rows: [Wrong; 2]) {
    let row = |(line, (from, to), kind): Wrong| {
        format!(
            r#"{{"at":{{"line":{line},"col":{from},"endLine":{line},"endCol":{to}}},"text":"now may be earlier","kind":"{kind}"}}"#
        )
    };
    let rows = rows.map(row);
    host.find("diagnostics", &format!("[{}]", rows.join(",")));
    host.find("hints", "[]");
    let draft = hub.model.wire.drafts.get(&shown_file());
    let text = draft.map_or_else(String::new, |draft| draft.text.clone());
    acts(hub, LangAct::Look(text));
    answered(hub, host);
}

fn carded(hub: &mut Hub) {
    warned(hub);
    shows(hub, |shows| shows.card = at("saturating_sub"));
}

fn warned(hub: &mut Hub) {
    let mut host = shown(hub, "[]");
    let row = r#"{"at":{"line":6,"col":31,"endLine":6,"endCol":45},"text":"the count can go no lower than zero","kind":"warning"}"#;
    host.find("diagnostics", &format!("[{row}]"));
    host.find(
        "hover",
        r#"[{"text":"```rust\ncore::num\n```\n```rust\npub const fn saturating_sub(self, rhs: u32) -> u32\n```\n\n---\n\nSubtracts, and stops at zero."}]"#,
    );
    acts(hub, LangAct::Look(TEXT.to_owned()));
    let ask = at("saturating_sub").unwrap_or_default();
    acts(hub, LangAct::Ask(Ask::Hover, ask));
    answered(hub, &mut host);
}

fn outlined(hub: &mut Hub) {
    let mut host = shown(hub, "[]");
    let rows = [
        ("Bucket", "struct", 2, 0),
        ("impl Bucket", "object", 4, 0),
        ("take", "method", 5, 1),
        ("upload", "function", 11, 0),
    ];
    let rows = rows.map(|(name, kind, line, deep)| {
        let place = format!(r#"{{"line":{line},"col":1,"endLine":{line},"endCol":2}}"#);
        format!(
            r#"{{"text":"{name}","kind":"{kind}","path":"{FILE}","at":{place},"depth":{deep}}}"#
        )
    });
    host.find("outline", &format!("[{}]", rows.join(",")));
    acts(hub, LangAct::Ask(Ask::Outline, 0));
    answered(hub, &mut host);
}

fn trust(hub: &mut Hub) {
    shown(hub, r#"{"items":[],"trust":"unasked"}"#);
}

fn changes(hub: &mut Hub) {
    let mut host = shown(hub, "[]");
    let hit = |line: usize, text: &str| {
        let ranges = text
            .match_indices("take")
            .map(|(at, was)| format!(r#"{{"at":{at},"cut":{},"put":"try_take"}}"#, was.len()));
        let ranges: Vec<String> = ranges.collect();
        format!(
            r#"{{"line":{line},"at":0,"text":{text:?},"ranges":[{}]}}"#,
            ranges.join(",")
        )
    };
    let file = |path: &str, hits: &[String]| {
        format!(
            r#"{{"path":"{path}","hash":"h","hits":[{}]}}"#,
            hits.join(",")
        )
    };
    let here = [
        hit(5, "pub fn take(&mut self, n: u32) -> bool {"),
        hit(13, "bucket.take(néw)"),
    ];
    let there = [hit(
        31,
        "let spare = café.take(2) || self.fallback.take(1); // 🦀",
    )];
    let files = [
        file(FILE, &here),
        file("src/routes/upload.rs", &there),
        file("tests/limits.rs", &[hit(8, "assert!(bucket.take(1));")]),
    ];
    let files = files.join(",");
    host.find(
        "rename",
        &format!(r#"[{{"text":"try_take","files":[{files}]}}]"#),
    );
    let name = at("take(&mut").unwrap_or_default();
    acts(hub, LangAct::Renames(name));
    acts(hub, LangAct::Ask(Ask::Rename("try_take".to_owned()), name));
    answered(hub, &mut host);
    acts(hub, LangAct::Tick(2));
}
