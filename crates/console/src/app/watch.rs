use std::time::Duration;

use agent_client_protocol_schema::v2 as acp;
use serde_json::{Value, json};
use yi_types::acp::{AcpJobOutput, JOB_OUTPUT_METHOD};

use super::{App, Outbound, RequestKind};
use crate::layout::PaneId;
use crate::model::{PaneContent, SessionId};

const POLL: Duration = Duration::from_millis(300);

impl App {
    pub(super) fn pump_watches(&mut self, outbound: &Outbound) {
        if !self.connected() {
            return;
        }
        let now = self.clock.now();
        let mut due = Vec::new();
        for (id, pane) in &mut self.state.panes {
            let PaneContent::Terminal(pty) = &mut pane.content else {
                continue;
            };
            let exited = pty.exited();
            let Some(watch) = pty.watching_mut() else {
                continue;
            };
            let rested = watch
                .asked
                .is_none_or(|at| now.saturating_duration_since(at) >= POLL);
            if !exited && !watch.waiting && rested {
                (watch.asked, watch.waiting) = (Some(now), true);
                due.push((*id, watch.session.clone(), watch.job, watch.next));
            }
        }
        for (pane, session, job, since) in due {
            let params = json!({"sessionId": session.0, "job": job, "since": since});
            self.send_request(
                outbound,
                RequestKind::Watch(pane),
                JOB_OUTPUT_METHOD,
                params,
            );
        }
    }

    pub(super) fn absorb_watch(&mut self, pane: PaneId, reply: &Value) {
        let content = self
            .state
            .panes
            .get_mut(&pane)
            .map(|pane| &mut pane.content);
        let Some(PaneContent::Terminal(pty)) = content else {
            return;
        };
        if let Some(watch) = pty.watching_mut() {
            (watch.asked, watch.waiting) = (Some(self.clock.now()), false);
        }
        if let Some(why) = reply.pointer("/error/message").and_then(Value::as_str) {
            pty.lost(why);
        } else if let Some(output) = reply.get("result").cloned() {
            match serde_json::from_value::<AcpJobOutput>(output) {
                Ok(output) => pty.feed(&output),
                Err(error) => pty.lost(&error.to_string()),
            }
        }
        self.dirty = true;
    }

    pub(super) fn absorb_job(&mut self, session: &SessionId, update: &acp::SessionUpdate) {
        let acp::SessionUpdate::ToolCallUpdate(acp::ToolCallUpdate {
            raw_output: agent_client_protocol_schema::MaybeUndefined::Value(details),
            ..
        }) = update
        else {
            return;
        };
        let Some(job) = (details["backgrounded"] == true)
            .then(|| details["job"].as_u64())
            .flatten()
        else {
            return;
        };
        if !self.state.auto_watch
            || !self
                .state
                .panes
                .values()
                .any(|pane| pane.session() == Some(session))
        {
            return;
        }
        let (home, zone) = (self.state.focused_pane_id(), self.state.zone);
        if self.show_job(session, job, false).is_ok() {
            if let (Some(home), Some(tab)) = (home, self.state.tab_mut()) {
                tab.layout.focus_pane(home);
            }
            self.state.zone = zone;
        }
    }

    pub(super) fn open_watch(&mut self, session: &SessionId, job: u64) -> Result<(), String> {
        let pty =
            crate::pty::Pty::watch(session.clone(), job).map_err(|error| error.to_string())?;
        let home = self
            .state
            .focused_pane_id()
            .ok_or("There is no room for another pane.")?;
        self.place_terminal(home, pty)
            .ok_or("There is no room for another pane.")?;
        self.dirty = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::time::Instant;

    use yi_tui::colors::{ColorTier, Theme};
    use yi_types::acp::AcpShowStrength;

    use super::*;

    type TestResult = Result<(), Box<dyn Error>>;

    fn screen(app: &mut App, pane: PaneId) -> Result<(String, Vec<String>), Box<dyn Error>> {
        let content = app.state.panes.get_mut(&pane).map(|pane| &mut pane.content);
        let Some(PaneContent::Terminal(pty)) = content else {
            return Err("no watch pane".into());
        };
        let (title, lines) = pty.view(ratatui::layout::Rect::new(0, 0, 40, 6), &mut 0);
        let rows = lines
            .iter()
            .map(|line| line.to_string().trim_end().to_owned());
        Ok((title, rows.collect()))
    }

    fn asked(sent: &std::sync::mpsc::Receiver<String>) -> Vec<Value> {
        let frames = sent
            .try_iter()
            .filter_map(|line| serde_json::from_str(&line).ok());
        frames
            .filter(|frame: &Value| frame["method"] == JOB_OUTPUT_METHOD)
            .collect()
    }

    /// Dies with a quiet show taking keys, a misplaced or early read, or reads once it settled.
    #[test]
    fn a_shown_job_is_read_a_slice_at_a_time_until_it_settles() -> TestResult {
        let mut app = App::new("/r".to_owned(), Theme::new(ColorTier::TrueColor, true));
        app.clock = yi_tui::motion::Clock::Fixed(Instant::now());
        let home = app.state.focused_pane_id().ok_or("a pane")?;
        let session = SessionId("s1".to_owned());
        let pane = app.state.panes.get_mut(&home).ok_or("the pane")?;
        pane.content = PaneContent::Session {
            session: Some(session.clone()),
            chat: None,
        };
        let ask = yi_types::acp::AcpShowParams {
            session_id: "s1".to_owned(),
            address: "job://3".to_owned(),
            cwd: "/r".to_owned(),
            strength: AcpShowStrength::Tab,
        };
        let shown = app.shown(&ask);
        assert_eq!(shown.outcome, yi_types::acp::AcpShowOutcome::Tab);
        assert_eq!(app.state.focused_pane_id(), Some(home), "the keys stay");
        let watch = (app.state.panes.iter())
            .find(|(_, pane)| matches!(&pane.content, PaneContent::Terminal(pty) if pty.watching().is_some()))
            .map(|(id, _)| *id)
            .ok_or("no watch pane opened")?;
        app.shown(&ask);
        let watches = (app.state.panes.values())
            .filter(|pane| matches!(&pane.content, PaneContent::Terminal(_)))
            .count();
        assert_eq!(watches, 1, "a job shown twice is one pane");

        let (outbound, sent) = crate::client::Outbound::capture();
        app.pump_watches(&outbound);
        assert!(
            asked(&sent).is_empty(),
            "nothing is asked of a daemon not connected"
        );
        app.state.link = crate::model::Link::Connected;
        app.pump_watches(&outbound);
        app.pump_watches(&outbound);
        let first = asked(&sent);
        assert_eq!(first.len(), 1, "one read until it is answered");
        let params = first.first().map(|frame| frame["params"].clone());
        assert_eq!(
            params,
            Some(json!({"sessionId": "s1", "job": 3, "since": 0}))
        );
        app.clock.advance(POLL);
        app.pump_watches(&outbound);
        assert!(
            asked(&sent).is_empty(),
            "a slow answer is waited for, not asked over"
        );

        let output = json!({"command": "cargo build", "text": "one\ntwo\n", "next": 8, "dropped": 0, "done": false});
        app.absorb_watch(watch, &json!({"result": output}));
        let (title, rows) = screen(&mut app, watch)?;
        assert_eq!(title, "⌕ job 3 · cargo build");
        assert_eq!(
            rows.get(..2).map(<[String]>::to_vec),
            Some(vec!["one".to_owned(), "two".to_owned()])
        );
        app.pump_watches(&outbound);
        assert!(asked(&sent).is_empty(), "not again before the poll");
        app.clock.advance(POLL);
        app.pump_watches(&outbound);
        let next = asked(&sent)
            .first()
            .map(|frame| frame["params"]["since"].clone());
        assert_eq!(next, Some(json!(8)));

        let done = json!({"command": "cargo build", "text": "", "next": 8, "dropped": 0, "done": true, "exitCode": 0});
        app.absorb_watch(watch, &json!({"result": done}));
        assert!(screen(&mut app, watch)?.0.ends_with("[exited 0]"));
        app.clock.advance(POLL);
        app.pump_watches(&outbound);
        assert!(asked(&sent).is_empty(), "a settled job is not read again");
        Ok(())
    }

    /// Dies with a watch that keeps asking for a lost job, or that types into a job's pane.
    #[test]
    fn a_job_the_worker_lost_ends_the_watch_and_takes_no_keys() -> TestResult {
        let mut app = App::new("/r".to_owned(), Theme::new(ColorTier::TrueColor, true));
        app.open_watch(&SessionId("s1".to_owned()), 9)?;
        let watch = app.state.focused_pane_id().ok_or("the watch pane")?;
        let refusal = json!({"error": {"code": -32602, "message": "no job 9"}});
        app.absorb_watch(watch, &refusal);
        assert!(screen(&mut app, watch)?.0.ends_with("[exited no job 9]"));
        let content = app
            .state
            .panes
            .get_mut(&watch)
            .map(|pane| &mut pane.content);
        let Some(PaneContent::Terminal(pty)) = content else {
            return Err("no watch pane".into());
        };
        let typed = pty.send(b"ls\r").map_err(|error| error.to_string());
        assert_eq!(
            typed,
            Err("this pane watches job 9; it takes no keys".to_owned())
        );
        Ok(())
    }
}

#[cfg(test)]
mod auto {
    use super::*;

    type Home = (App, PaneId, SessionId);

    fn app_with_session() -> Result<Home, Box<dyn std::error::Error>> {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/r".to_owned(), theme);
        let home = app.state.focused_pane_id().ok_or("a pane")?;
        let session = SessionId("s1".to_owned());
        let pane = app.state.panes.get_mut(&home).ok_or("the pane")?;
        pane.content = PaneContent::Session {
            session: Some(session.clone()),
            chat: None,
        };
        Ok((app, home, session))
    }

    fn backgrounded() -> acp::SessionUpdate {
        acp::SessionUpdate::ToolCallUpdate(
            acp::ToolCallUpdate::new("c1").raw_output(json!({"job": 4, "backgrounded": true})),
        )
    }

    fn watch_panes(app: &App) -> Vec<u64> {
        (app.state.panes.values())
            .filter_map(|pane| match &pane.content {
                PaneContent::Terminal(pty) => pty.watching().map(|watch| watch.job),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn repeated_updates_reuse_the_watch() -> Result<(), Box<dyn std::error::Error>> {
        let (mut app, home, session) = app_with_session()?;
        app.state.auto_watch = true;
        app.absorb_job(&session, &backgrounded());
        app.absorb_job(&session, &backgrounded());
        assert_eq!(
            watch_panes(&app),
            [4],
            "a repeated update duplicated the watch"
        );
        assert_eq!(app.state.focused_pane_id(), Some(home));
        Ok(())
    }

    /// Dies with the `console.autoWatch` row read by a wrong id, so the toggle does nothing.
    #[test]
    fn the_auto_watch_settings_row_turns_the_watch_on() -> Result<(), Box<dyn std::error::Error>> {
        let (mut app, home, session) = app_with_session()?;
        let mut rows: Vec<serde_json::Value> = yi_types::settings::rows()
            .into_iter()
            .map(serde_json::to_value)
            .collect::<Result<_, _>>()?;
        for row in &mut rows {
            if row["id"] == "console.autoWatch" {
                row["value"] = json!(true);
            }
        }
        app.absorb_settings(home, false, &json!({"result": {"rows": rows}}));
        assert!(app.state.auto_watch);
        app.absorb_job(&session, &backgrounded());
        assert_eq!(watch_panes(&app), [4]);
        Ok(())
    }

    /// Dies with `console.autoWatch` off opening a pane, on opening none, or taking the keys.
    #[test]
    fn a_backgrounded_command_opens_a_quiet_watch_only_with_auto_watch_on()
    -> Result<(), Box<dyn std::error::Error>> {
        let (mut app, home, session) = app_with_session()?;
        app.absorb_job(&session, &backgrounded());
        assert_eq!(app.state.panes.len(), 1, "off by default");
        app.state.auto_watch = true;
        let finished = acp::SessionUpdate::ToolCallUpdate(
            acp::ToolCallUpdate::new("c2").raw_output(json!({"exitCode": 0})),
        );
        app.absorb_job(&session, &finished);
        assert_eq!(
            app.state.panes.len(),
            1,
            "a command that finished in the foreground"
        );
        app.absorb_job(&session, &backgrounded());
        assert_eq!(watch_panes(&app), [4]);
        assert_eq!(app.state.focused_pane_id(), Some(home), "the keys stay");
        Ok(())
    }
}
