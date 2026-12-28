use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Direction;
use serde_json::Value;
use yi_tui::port::SessionPort;

use crate::client::Outbound;
use crate::keys::Action;
use crate::layout::PaneId;
use crate::model::{PaneContent, SessionId, SessionStatus};
use crate::records::{self, List, Pick, Reads, Records, Row};

use super::{App, RequestKind};

/// The soonest an open lists pane reads its chat again; another list, `r` in the logs and the log's
/// reply are read at once.
const REFRESH: Duration = Duration::from_millis(250);

impl App {
    fn records_mut(&mut self, pane: PaneId) -> Option<&mut Records> {
        match &mut self.state.panes.get_mut(&pane)?.content {
            PaneContent::Records(records) => Some(records),
            _ => None,
        }
    }

    pub(super) fn on_records(&self) -> bool {
        let pane = self.state.focused_pane();
        pane.is_some_and(|pane| matches!(pane.content, PaneContent::Records(_)))
    }

    /// Opens the lists beside the focused chat, on the findings; from the lists it closes them.
    pub(super) fn toggle_records(&mut self, outbound: &Outbound) {
        if self.on_records() {
            return self.apply_action(outbound, Action::ClosePane);
        }
        let pane = self.state.focused_pane_id();
        let Some(session) = pane.and_then(|pane| self.chat_of(pane)) else {
            return self.note("open a chat first; the lists are of one chat's work");
        };
        let shown = (self.state.tab().into_iter())
            .flat_map(|tab| tab.layout.pane_ids())
            .find(|id| {
                let pane = self.state.panes.get(id).map(|pane| &pane.content);
                matches!(pane, Some(PaneContent::Records(records)) if records.session == session)
            });
        match shown {
            Some(pane) => self.focus_pane(pane),
            None => {
                self.split_share(Direction::Horizontal, 0.5);
                if let Some(pane) = self.state.focused_pane_mut() {
                    pane.content = PaneContent::Records(Box::new(Records::new(session)));
                    pane.scroll_from_bottom = crate::panes::TOP;
                }
            }
        }
        self.dirty = true;
    }

    fn reads(&self, session: &SessionId) -> Reads {
        let status = self.state.sessions.get(session).map(|row| row.status);
        let chat = self.state.chat(session);
        Reads {
            rev: chat.map(|chat| chat.port.rev),
            live: match status {
                Some(SessionStatus::Blocked) => Some("waiting on you"),
                Some(SessionStatus::Working) => Some("running"),
                _ => None,
            },
            folder: chat.map_or_else(String::new, |chat| chat.app.cwd().to_owned()),
        }
    }

    /// Builds the open lists whose chat changed since, and times a running step again.
    fn build_records(&mut self, now: Instant) {
        let open = self.state.panes.iter();
        let due: Vec<(PaneId, Reads)> = open
            .filter_map(|(id, pane)| {
                let PaneContent::Records(records) = &pane.content else {
                    return None;
                };
                let reads = self.reads(&records.session);
                let due = records.built.as_ref().is_none_or(|(at, was)| {
                    let clock = records.list == List::Trace && reads.live.is_some();
                    now.saturating_duration_since(*at) >= REFRESH && (clock || *was != reads)
                });
                due.then_some((*id, reads))
            })
            .collect();
        for (pane, reads) in due {
            let Some(records) = self.records_mut(pane) else {
                continue;
            };
            let blank = Records::new(records.session.clone());
            let mut records = std::mem::replace(records, blank);
            records.build(|records| self.build_rows(records, reads, now));
            self.dirty = true;
            if let Some(place) = self.records_mut(pane) {
                *place = records;
            }
        }
    }

    fn build_rows(&self, records: &mut Records, reads: Reads, now: Instant) {
        #[cfg(test)]
        {
            records.builds += 1;
        }
        let was = records.built.take().and_then(|(_, was)| was.rev);
        let Some(chat) = self.state.chat(&records.session) else {
            let closed = "This session's chat is closed. Open it again to read its lists.";
            records.rows = vec![Row::cut("closed", closed.to_owned())];
            records.trace = records::Trace::default();
            records.built = Some((now, reads));
            return;
        };
        match records.list {
            List::Findings => {
                let claims = chat.port.claims(false).unwrap_or_default();
                let todos = chat.port.todo_list();
                let goal = chat.port.goal_record();
                records.rows =
                    records::findings(todos.as_ref(), goal.as_ref(), &claims, chat.app.cwd());
            }
            List::Trace => {
                let rows = &mut records.rows;
                if was != reads.rev {
                    records.trace.read(rows, &chat.port.drawn());
                }
                records.trace.time(rows, reads.live, crate::model::now_ms());
            }
            List::Logs => records.rows = records::logs(&chat.port.drawn(), records.log.as_ref()),
        }
        records.built = Some((now, reads));
    }

    pub(super) fn tick_records(&mut self, outbound: &Outbound, now: Instant) {
        self.build_records(now);
        let open = self.state.panes.iter_mut();
        let asked: Vec<(PaneId, SessionId)> = open
            .filter_map(|(id, pane)| match &mut pane.content {
                PaneContent::Records(records) => {
                    std::mem::take(&mut records.read).then(|| (*id, records.session.clone()))
                }
                _ => None,
            })
            .collect();
        for (pane, session) in asked {
            self.send_request(
                outbound,
                RequestKind::Log(pane),
                yi_types::acp_method::READ_METHOD,
                serde_json::json!({"sessionId": session.0, "address": "log://worker"}),
            );
        }
    }

    /// The log's text, or the refusal in the host's words; a reply with neither says it was late.
    pub(super) fn absorb_log(&mut self, pane: PaneId, reply: &Value) {
        let text = reply.pointer("/result/text").and_then(Value::as_str);
        let why = reply.pointer("/error/message").and_then(Value::as_str);
        if let Some(records) = self.records_mut(pane) {
            records.log = Some(match text {
                Some(text) => Ok(text.to_owned()),
                None => Err(why.unwrap_or("the daemon did not answer").to_owned()),
            });
            records.built = None;
        }
    }

    pub(super) fn records_key(&mut self, key: KeyEvent) {
        let Some(pane) = self.state.focused_pane_id() else {
            return;
        };
        let Some(records) = self.records_mut(pane) else {
            return;
        };
        let last = records.rows.len().saturating_sub(1);
        records.follow = true;
        match key.code {
            KeyCode::Up => records.at = records.at.saturating_sub(1),
            KeyCode::Down => records.at = records.at.saturating_add(1).min(last),
            KeyCode::Enter => records.toggle(records.at),
            KeyCode::Char('s') => {
                let next = records.list.next();
                return self.records_pick(pane, Pick::List(next));
            }
            KeyCode::Char('r') if records.list == List::Logs => {
                records.read = true;
                records.built = None;
            }
            KeyCode::Char('a') => return self.attach_row(pane),
            _ => {}
        }
        self.dirty = true;
    }

    pub(super) fn records_pick(&mut self, pane: PaneId, pick: Pick) {
        self.focus_pane(pane);
        if let Some(records) = self.records_mut(pane) {
            match pick {
                Pick::List(list) => records.show(list),
                Pick::Row(at) => records.toggle(at),
            }
        }
        if matches!(pick, Pick::List(_))
            && let Some(open) = self.state.panes.get_mut(&pane)
        {
            open.scroll_from_bottom = crate::panes::TOP;
        }
        self.dirty = true;
    }

    /// `a` puts the picked row in its chat's draft; the lists keep the focus, so more can follow.
    fn attach_row(&mut self, pane: PaneId) {
        let Some(records) = self.records_mut(pane) else {
            return;
        };
        let thing = records.list.thing();
        let Some(row) = records.rows.get(records.at) else {
            return self.note("this list is empty; there is nothing to attach");
        };
        if row.cut {
            return self.note("this row only tells about the list; pick another to attach");
        }
        let (text, words) = (row.text.clone(), row.words(records.list));
        let session = records.session.clone();
        let said = match self.attach_thing(&session, thing, &text, &words) {
            Ok(mark) => format!("{mark} is in the chat's draft"),
            Err(why) => why,
        };
        self.note(&said);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use yi_types::entry::Entry;

    use super::*;
    use crate::app::port::Replay;

    type Check = Result<(), Box<dyn std::error::Error>>;

    fn call(at: usize, parent: &str, size: usize) -> Result<[Entry; 2], serde_json::Error> {
        let (reply, result) = (format!("reply-{at}"), format!("result-{at}"));
        let entry = |id: &str, parent: &str, message: Value| {
            serde_json::from_value(
                json!({"type": "message", "id": id, "parentId": parent, "seq": 0,
                "timestamp": at, "message": message}),
            )
        };
        Ok([
            entry(
                &reply,
                parent,
                json!({"role": "assistant", "content": [{"type": "toolCall", "id": "c0",
                    "name": "bash", "arguments": {"command": format!("é run {at}")}}], "api": "a",
                    "provider": "p", "model": "m", "usage": yi_types::message::Usage::zero(),
                    "stopReason": "toolUse", "timestamp": 0}),
            )?,
            entry(
                &result,
                &reply,
                json!({"role": "toolResult", "toolCallId": "c0", "toolName": "bash", "content":
                    [{"type": "text", "text": "é".repeat(size)}], "isError": false, "timestamp": 0}),
            )?,
        ])
    }

    /// An app whose one pane lists a chat of one turn of `calls` calls.
    fn listing(calls: usize, size: usize) -> Result<App, Box<dyn std::error::Error>> {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::Ansi16, true);
        let mut app = App::new("/repo".to_owned(), theme);
        let session = SessionId("s1".to_owned());
        let asked = json!({"type": "message", "id": "asked", "parentId": null, "seq": 0,
            "timestamp": 0, "message": {"role": "user", "content": "go", "attribution": "user",
            "timestamp": 0}});
        let mut entries: Vec<Entry> = vec![serde_json::from_value(asked)?];
        for at in 0..calls {
            let parent = entries.last().map_or("", Entry::id).to_owned();
            entries.extend(call(at, &parent, size)?);
        }
        let mut chat = app.make_chat(&session);
        let replay = Replay {
            from: 0,
            last: true,
            leaf: entries.last().map(|entry| entry.id().to_owned()),
            name: None,
            goal: None,
            todos: None,
            context_window: None,
            child: None,
            stats: None,
        };
        chat.port.absorb_replay(&replay, entries);
        app.state.parked.insert(session.clone(), chat);
        let pane = app.state.focused_pane_mut().ok_or("a pane")?;
        pane.content = PaneContent::Records(Box::new(Records::new(session)));
        Ok(app)
    }

    fn listed(app: &mut App) -> Result<&mut Records, &'static str> {
        let pane = app.state.focused_pane_id().ok_or("a pane")?;
        app.records_mut(pane).ok_or("its lists")
    }

    /// Dies with an open list built again and again for a chat nothing happens in, which held the
    /// screen for a third of a second four times a second beside a long one.
    #[test]
    fn a_list_is_built_when_its_chat_changes_and_not_while_it_rests() -> Check {
        let mut app = listing(300, 3_000)?;
        let (outbound, _sent) = Outbound::capture();
        let start = Instant::now();
        // Each round adds one call, so the trace holds 301 of them: a reply and a call each.
        for (list, rows) in [(List::Findings, 0), (List::Trace, 603), (List::Logs, 42)] {
            listed(&mut app)?.show(list);
            let mut at = start;
            app.tick_records(&outbound, at);
            let built = listed(&mut app)?.builds;
            assert_eq!(listed(&mut app)?.rows.len(), rows, "{list:?}");
            for _ in 0..200 {
                at += Duration::from_millis(50);
                app.dirty = false;
                app.tick_records(&outbound, at);
                assert!(!app.dirty, "{list:?} asked for a draw");
            }
            let again = listed(&mut app)?.builds;
            assert_eq!(again, built, "{list:?} was built over ten idle seconds");

            let chat = app.state.parked.get_mut(&SessionId("s1".to_owned()));
            let port = &mut chat.ok_or("the chat")?.port;
            let last = port
                .drawn()
                .last()
                .map_or("", |entry| entry.id())
                .to_owned();
            let [reply, result] = call(list as usize + 300, &last, 200)?;
            port.commit(reply, Vec::new());
            port.commit(result, Vec::new());
            at += REFRESH;
            app.tick_records(&outbound, at);
            assert_eq!(listed(&mut app)?.builds, built + 1, "{list:?}");
        }
        Ok(())
    }

    /// Dies with a press in one pane working another's control: the lists, the reviews, the
    /// debugger and the tests side by side, each scrolled or cut to its own room, in tall and short windows.
    #[test]
    fn each_press_lands_on_what_its_own_pane_drew_there() -> Check {
        use crate::debugger::Press;
        use crate::hit::Hit;
        use crate::model::{FileDiff, ReviewScope};
        use crate::panes::ReviewPick;
        use crate::tests_view::Spot;
        let mut app = listing(80, 10)?;
        let (outbound, _sent) = Outbound::capture();
        listed(&mut app)?.show(List::Trace);
        app.tick_records(&outbound, Instant::now());
        let session = listed(&mut app)?.session.clone();
        let diff = app.state.diffs.entry(session.clone()).or_default();
        for path in ["src/é.rs", "src/b.rs", "src/c.rs"] {
            let lines: String = (1..=30).map(|at| format!("+{path} {at}\n")).collect();
            let file = FileDiff {
                patch: format!("--- a/{path}\n+++ b/{path}\n@@ -0,0 +1,30 @@\n{lines}"),
                added: 30,
                removed: 0,
                tracked: true,
                serving: None,
                turn: 0,
            };
            diff.insert(path.to_owned(), file);
        }
        let recorded = include_str!("../../../types/tests/fixtures/acp/methods/commit-v1.jsonl");
        let frames = recorded.lines().map(serde_json::from_str::<Value>);
        let looked = frames
            .filter_map(Result::ok)
            .find(|frame| frame["id"] == "changes" && frame.get("result").is_some());
        app.commit_answered(
            &session,
            &crate::commit::Ask::Changes,
            &looked.ok_or("no look")?,
        );
        let review = |scope| PaneContent::SessionDiff {
            session: session.clone(),
            scope,
            drawn: None,
            ui: Box::default(),
        };
        let lists = app.state.focused_pane_id().ok_or("a pane")?;
        app.split_share(Direction::Horizontal, 0.5);
        app.state.focused_pane_mut().ok_or("a pane")?.content = review(ReviewScope::Session);
        app.focus_pane(lists);
        app.split_share(Direction::Vertical, 0.5);
        app.state.focused_pane_mut().ok_or("a pane")?.content = review(ReviewScope::Uncommitted);
        let on_right = app.state.panes.iter().find(|(_, pane)| {
            matches!(&pane.content, PaneContent::SessionDiff { scope, .. }
                if *scope == ReviewScope::Session)
        });
        let on_right = *on_right.ok_or("a review")?.0;
        app.focus_pane(on_right);
        app.split_share(Direction::Vertical, 0.5);
        let debugger = crate::debugger::Debugger::new(session.clone());
        app.state.focused_pane_mut().ok_or("a pane")?.content =
            PaneContent::Debugger(Box::new(debugger));
        app.split_share(Direction::Horizontal, 0.5);
        let tests = crate::tests_view::TestsPane::new(session.clone(), "/repo".to_owned());
        app.state.focused_pane_mut().ok_or("a pane")?.content = PaneContent::Tests(Box::new(tests));
        let found: Vec<Value> = (1..=30)
            .map(|at| json!({"name": format!("été_{at}"), "line": at, "state": "idle"}))
            .collect();
        let found = json!({"path": "src/é.rs", "tests": found});
        let bench = app.tests.benches.entry(session.clone()).or_default();
        bench.want();
        let (ask, _) = bench.ask(&session.0).ok_or("nothing is asked")?;
        let list = json!({"sessionId": "s1", "rev": 1, "full": true, "files": [found]});
        bench.answered(ask, Ok(serde_json::from_value(list)?));
        let state = json!({"began": 1, "rev": 1, "status": "paused",
            "frames": [{"name": "take", "line": 3}]});
        app.debug_answered(&session, true, &json!({"result": {"state": state}}));
        let theme = app.theme;
        let mut seen = std::collections::HashSet::new();
        for tall in 8..50 {
            for pane in app.state.panes.values_mut() {
                pane.scroll_from_bottom = 20;
            }
            if let Some(bench) = app.tests.benches.get_mut(&session) {
                bench.walk(1);
            }
            let screen = ratatui::backend::TestBackend::new(180, tall);
            let mut terminal = ratatui::Terminal::new(screen)?;
            terminal.draw(|frame| {
                let mut view = crate::render::compute_view(&mut app, frame.area(), &theme);
                crate::render::render(&mut app, frame, &mut view, &theme);
            })?;
            let buffer = terminal.backend().buffer();
            let hits = app.hits.as_ref().ok_or("nothing was drawn")?;
            for (at, hit) in &hits.controls {
                let (own, kind, words) = match hit {
                    Hit::Record(own, crate::records::Pick::Row(nth)) => {
                        let pane = app.state.panes.get(own).map(|pane| &pane.content);
                        let Some(PaneContent::Records(records)) = pane else {
                            return Err("no lists".into());
                        };
                        let words = records.rows[*nth].text.chars().take(12).collect();
                        (own, "row", words)
                    }
                    Hit::Review(own, ReviewPick::Line(_, line)) => {
                        (own, "line", format!("{line} │"))
                    }
                    Hit::Review(own, ReviewPick::Tick(at)) => {
                        let stop = app.state.diffs[&session].commit.stops().swap_remove(*at);
                        let words = match stop.hunk {
                            Some(hunk) => format!("[x] piece {}", hunk + 1),
                            None => "[x] src/limit".to_owned(),
                        };
                        (own, "box", words)
                    }
                    Hit::Tests(own, Spot::Row(row) | Spot::Run(row)) => {
                        let bench = &app.tests.benches[&session];
                        let test = bench.rows().get(*row).and_then(|row| bench.test(*row));
                        let words = test.map_or("src/é.rs", |(_, test)| &test.name);
                        (own, "test", words.to_owned())
                    }
                    Hit::Debug(own, Press::Key('x')) => (own, "control", "stop".to_owned()),
                    Hit::Record(own, _)
                    | Hit::Review(own, _)
                    | Hit::Debug(own, _)
                    | Hit::Tests(own, _) => (own, "", String::new()),
                    _ => continue,
                };
                let (_, room) = (hits.panes.iter())
                    .find(|(id, _)| id == own)
                    .ok_or("a control of no pane")?;
                assert_eq!(at.intersection(*room), *at, "{hit:?} in {tall} rows");
                let row: String = (room.x..room.right())
                    .filter_map(|x| buffer.cell((x, at.y)).map(|cell| cell.symbol()))
                    .collect();
                assert!(row.contains(&words), "{hit:?} in {tall} rows: {row}");
                seen.insert(kind);
            }
        }
        for kind in ["row", "line", "box", "test", "control"] {
            assert!(seen.contains(kind), "no {kind} was looked for");
        }
        Ok(())
    }
}
