use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_types::acp::{AcpHandoffDone, AcpHandoffParams, AcpHandoffResult, HANDOFF_DONE_METHOD};

use super::{App, Outbound, RequestKind};
use crate::layout::PaneId;
use crate::model::{PaneContent, SessionId};
use crate::pty::Pty;

const DRAIN: Duration = Duration::from_secs(1);

pub(crate) struct Handoff {
    pane: PaneId,
    session: String,
    number: u64,
    screen: Arc<Mutex<vt100::Parser>>,
    exited: Option<Instant>,
    done: Option<AcpHandoffDone>,
}

fn refused(note: &str) -> AcpHandoffResult {
    AcpHandoffResult {
        opened: false,
        note: Some(note.to_owned()),
    }
}

impl App {
    pub(super) fn hand_off(&mut self, outbound: &Outbound, id: &Value, params: &AcpHandoffParams) {
        let result = self.handed(params);
        if !outbound.send(&json!({"jsonrpc": "2.0", "id": id, "result": result})) {
            self.note("send failed: hand-off answer not delivered");
        }
        self.dirty = true;
    }

    fn handed(&mut self, params: &AcpHandoffParams) -> AcpHandoffResult {
        let session = SessionId(params.session_id.clone());
        let ids = self.state.tab().map(|tab| tab.layout.pane_ids());
        let panes = &self.state.panes;
        let on = |id: &PaneId| panes.get(id).and_then(|pane| pane.session()) == Some(&session);
        let Some(from) = ids.and_then(|ids| ids.into_iter().find(on)) else {
            return refused("That session is not on screen.");
        };
        if params.line.contains(['\r', '\n']) {
            return refused(
                "The line holds a line break, which would run it before the user's Enter.",
            );
        }
        if self.live_handoff_pane(&params.session_id).is_some() {
            return refused(
                "A hand-off is already open for this session; finish or close it first.",
            );
        }
        match self.spawn_shell(&params.cwd) {
            Ok(pty) => self.hand(from, pty, params),
            Err(error) => refused(&format!("The shell did not start: {error}.")),
        }
    }

    fn live_handoff_pane(&self, session: &str) -> Option<PaneId> {
        self.handoff_panes.iter().find_map(|(pane, owner)| {
            let live = owner == session
                && self.state.panes.get(pane).is_some_and(
                    |pane| matches!(&pane.content, PaneContent::Terminal(pty) if !pty.exited()),
                );
            live.then_some(*pane)
        })
    }

    fn reusable_handoff_pane(&self, session: &str) -> Option<PaneId> {
        let tab = self.state.tab()?;
        let ids = tab.layout.pane_ids();
        self.handoff_panes.iter().find_map(|(pane, owner)| {
            let unreported = self
                .handoffs
                .iter()
                .any(|h| h.pane == *pane && h.done.is_none());
            let reusable = owner == session
                && ids.contains(pane)
                && !unreported
                && self.state.panes.get(pane).is_some_and(
                    |pane| matches!(&pane.content, PaneContent::Terminal(pty) if pty.exited()),
                );
            reusable.then_some(*pane)
        })
    }

    /// Invariant: the line is pasted with no carriage return; only the user's Enter runs it.
    fn hand(&mut self, from: PaneId, mut pty: Pty, params: &AcpHandoffParams) -> AcpHandoffResult {
        if self.live_handoff_pane(&params.session_id).is_some() {
            return refused(
                "A hand-off is already open for this session; finish or close it first.",
            );
        }
        pty.set_title(format!("⇄ hand-off {}", params.handoff));
        if let Err(error) = pty.paste(&params.line) {
            return refused(&format!("The line was not typed: {error}."));
        }
        let screen = pty.screen();
        let pane = match self.reusable_handoff_pane(&params.session_id) {
            Some(pane) => {
                if let Some(slot) = self.state.panes.get_mut(&pane) {
                    slot.content = PaneContent::Terminal(Box::new(pty));
                    slot.scroll_from_bottom = 0;
                }
                self.focus_pane(pane);
                pane
            }
            None => {
                let Some(pane) = self.place_terminal(from, pty) else {
                    return refused("There is no room for another pane.");
                };
                self.handoff_panes.insert(pane, params.session_id.clone());
                pane
            }
        };
        self.handoffs.push(Handoff {
            pane,
            session: params.session_id.clone(),
            number: params.handoff,
            screen,
            exited: None,
            done: None,
        });
        let note = "the agent handed you a command: press Enter to run it";
        self.flash = Some((note.to_owned(), self.clock.now()));
        AcpHandoffResult {
            opened: true,
            note: None,
        }
    }

    pub(super) fn pump_handoffs(&mut self, outbound: &Outbound) {
        let now = Instant::now();
        for handoff in self.handoffs.iter_mut().filter(|h| h.done.is_none()) {
            let content = self
                .state
                .panes
                .get(&handoff.pane)
                .map(|pane| &pane.content);
            let exit_code = match content {
                Some(PaneContent::Terminal(pty)) if pty.exited() => {
                    let at = *handoff.exited.get_or_insert(now);
                    let settled = pty.drained() || now.saturating_duration_since(at) >= DRAIN;
                    settled.then(|| pty.exit_code())
                }
                Some(PaneContent::Terminal(_)) => None,
                _ => Some(None),
            };
            if let Some(exit_code) = exit_code {
                handoff.done = Some(AcpHandoffDone {
                    session_id: handoff.session.clone(),
                    handoff: handoff.number,
                    exit_code,
                    output: crate::pty::text(&handoff.screen),
                });
            }
        }
        if !self.connected() {
            return;
        }
        let (done, open) = std::mem::take(&mut self.handoffs)
            .into_iter()
            .partition(|handoff| handoff.done.is_some());
        self.handoffs = open;
        let panes = &self.state.panes;
        self.handoff_panes.retain(|pane, _| {
            panes
                .get(pane)
                .is_some_and(|pane| matches!(&pane.content, PaneContent::Terminal(_)))
        });
        for done in done.into_iter().filter_map(|handoff: Handoff| handoff.done) {
            let params = serde_json::to_value(done).unwrap_or_default();
            self.send_request(outbound, RequestKind::Handoff, HANDOFF_DONE_METHOD, params);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::sync::mpsc::Receiver;

    use yi_tui::colors::{ColorTier, Theme};
    use yi_types::acp::AcpJobOutput;

    use super::*;

    type TestResult = Result<(), Box<dyn Error>>;

    fn console() -> Result<(App, PaneId), Box<dyn Error>> {
        let mut app = App::new("/r".to_owned(), Theme::new(ColorTier::TrueColor, true));
        let home = app.state.focused_pane_id().ok_or("a pane")?;
        let pane = app.state.panes.get_mut(&home).ok_or("the pane")?;
        pane.content = PaneContent::Session {
            session: Some(SessionId("s1".to_owned())),
            chat: None,
        };
        Ok((app, home))
    }

    fn ask(handoff: u64, line: &str) -> AcpHandoffParams {
        AcpHandoffParams {
            session_id: "s1".to_owned(),
            handoff,
            line: line.to_owned(),
            cwd: "/r".to_owned(),
        }
    }

    fn handed_over(
        app: &mut App,
        from: PaneId,
        params: &AcpHandoffParams,
    ) -> Result<Receiver<Vec<u8>>, Box<dyn Error>> {
        let (pty, written) = crate::pty::tests::queued_terminal()?;
        let answer = app.hand(from, pty, params);
        assert_eq!(
            answer,
            AcpHandoffResult {
                opened: true,
                note: None
            }
        );
        Ok(written)
    }

    fn focused_pty(app: &mut App) -> Result<&mut Pty, Box<dyn Error>> {
        match app.state.focused_pane_mut().map(|pane| &mut pane.content) {
            Some(PaneContent::Terminal(pty)) => Ok(pty),
            _ => Err("the keys are not on a terminal".into()),
        }
    }

    fn shown(pty: &mut Pty, text: &str, exit_code: Option<i32>) {
        let (command, next, dropped) = (String::new(), 0, 0);
        let done = exit_code.is_some();
        pty.feed(&AcpJobOutput {
            command,
            text: text.to_owned(),
            next,
            dropped,
            done,
            exit_code,
        });
    }

    fn reported(sent: &Receiver<String>) -> Vec<Value> {
        let frames = sent
            .try_iter()
            .filter_map(|line| serde_json::from_str(&line).ok());
        let done = |frame: &Value| frame["method"] == HANDOFF_DONE_METHOD;
        frames
            .filter(done)
            .map(|frame: Value| frame["params"].clone())
            .collect()
    }

    /// Dies with the line run for the user, the keys left in the chat, or a hidden session.
    #[test]
    fn a_hand_off_types_the_line_into_a_focused_shell_and_never_enters_it() -> TestResult {
        let (mut app, home) = console()?;
        let line = "printf 'hi\\n'; exit";
        let written = handed_over(&mut app, home, &ask(4, line))?;
        let typed: Vec<u8> = written.try_iter().flatten().collect();
        assert_eq!(String::from_utf8(typed)?, line, "typed as is, no Enter");
        let pty = focused_pty(&mut app)?;
        let (title, _) = pty.view(ratatui::layout::Rect::new(0, 0, 60, 6), &mut 0);
        assert_eq!(title, "⇄ hand-off 4");
        let said = app.flash.as_ref().map(|(text, _)| text.as_str());
        assert_eq!(
            said,
            Some("the agent handed you a command: press Enter to run it")
        );

        let panes = app.state.panes.len();
        let mut elsewhere = ask(5, "ls; exit");
        elsewhere.session_id = "s2".to_owned();
        let hidden = app.handed(&elsewhere);
        assert_eq!(
            hidden.note.as_deref(),
            Some("That session is not on screen.")
        );
        assert!(!hidden.opened);
        let broken = app.handed(&ask(6, "ls\nrm -rf x; exit"));
        let early = "The line holds a line break, which would run it before the user's Enter.";
        assert_eq!(
            (broken.opened, broken.note.as_deref()),
            (false, Some(early))
        );
        assert_eq!(app.state.panes.len(), panes, "nothing more opened");
        Ok(())
    }

    /// Dies with the worker told never, twice, while down, the wrong status or only the screen.
    #[test]
    fn a_hand_off_is_reported_once_when_its_shell_exits_or_its_pane_closes() -> TestResult {
        let (mut app, home) = console()?;
        let (outbound, sent) = crate::client::Outbound::capture();
        let _keys = handed_over(&mut app, home, &ask(7, "seq 30; exit"))?;
        let lines: Vec<String> = (1..=30).map(|n| n.to_string()).collect();
        shown(
            focused_pty(&mut app)?,
            &format!("{}\n", lines.join("\n")),
            Some(3),
        );
        app.pump_handoffs(&outbound);
        assert!(
            reported(&sent).is_empty(),
            "nothing goes out while not connected"
        );
        app.state.link = crate::model::Link::Connected;
        app.pump_handoffs(&outbound);
        app.pump_handoffs(&outbound);
        let output = lines.join("\n");
        let want = json!({"sessionId": "s1", "handoff": 7, "exitCode": 3, "output": output});
        assert_eq!(
            reported(&sent),
            [want],
            "once, with its status and every line"
        );

        let _keys = handed_over(&mut app, home, &ask(8, "ssh host; exit"))?;
        shown(focused_pty(&mut app)?, "Password:", None);
        app.pump_handoffs(&outbound);
        assert!(reported(&sent).is_empty(), "a live shell is not reported");
        app.state.close_focused_pane().ok_or("no pane closed")?;
        app.pump_handoffs(&outbound);
        app.pump_handoffs(&outbound);
        let want = json!({"sessionId": "s1", "handoff": 8, "output": "Password:"});
        assert_eq!(reported(&sent), [want], "a closed pane has no status");
        Ok(())
    }

    /// Dies with hand-off 7 reporting the status of 8, which took over 7's unreported pane.
    #[test]
    fn an_unreported_hand_off_keeps_its_pane() -> TestResult {
        let (mut app, home) = console()?;
        let (outbound, sent) = crate::client::Outbound::capture();
        app.state.link = crate::model::Link::Connected;
        let _first = handed_over(&mut app, home, &ask(7, "true; exit"))?;
        shown(focused_pty(&mut app)?, "", Some(0));
        let _second = handed_over(&mut app, home, &ask(8, "false; exit"))?;
        shown(focused_pty(&mut app)?, "", Some(1));
        app.pump_handoffs(&outbound);
        let codes: Vec<(Value, Value)> = (reported(&sent).iter())
            .map(|done| (done["handoff"].clone(), done["exitCode"].clone()))
            .collect();
        assert_eq!(codes, [(json!(7), json!(0)), (json!(8), json!(1))]);
        Ok(())
    }

    #[test]
    fn a_live_hand_off_refuses_another_and_an_exited_one_is_reused() -> TestResult {
        let (mut app, home) = console()?;
        let (outbound, _sent) = crate::client::Outbound::capture();
        let _first = handed_over(&mut app, home, &ask(7, "seq 30; exit"))?;
        let pane = app.state.focused_pane_id().ok_or("a hand-off pane")?;
        assert_eq!(app.state.panes.len(), 2);

        let (pty, _written) = crate::pty::tests::queued_terminal()?;
        let refused = app.hand(home, pty, &ask(8, "ssh host; exit"));
        assert_eq!(
            refused.note.as_deref(),
            Some("A hand-off is already open for this session; finish or close it first.")
        );
        assert!(!refused.opened);
        assert_eq!(app.state.panes.len(), 2, "a live hand-off opens no pane");

        shown(focused_pty(&mut app)?, "done", Some(0));
        app.state.link = crate::model::Link::Connected;
        app.pump_handoffs(&outbound);
        assert!(app.handoffs.is_empty());

        let _second = handed_over(&mut app, home, &ask(9, "ssh host; exit"))?;
        assert_eq!(app.state.panes.len(), 2, "the exited pane was reused");
        assert_eq!(app.state.focused_pane_id(), Some(pane));
        let (title, _) =
            focused_pty(&mut app)?.view(ratatui::layout::Rect::new(0, 0, 60, 6), &mut 0);
        assert_eq!(title, "⇄ hand-off 9");
        Ok(())
    }
}
