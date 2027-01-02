use std::time::{Duration, Instant};

use ratatui::crossterm::event::{
    Event as CtEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};

use crate::app::{App, Bottom, Command};
use crate::approval::AskChoice;
use crate::cell::Cell;
use crate::focus::{FocusMove, focus_move, set_focus};
use crate::keymap::{Action, EvalContext, KeyCodeValue, KeyInput, SingleKey};
use crate::plantree::PlanTreeResult;
use crate::popup::{BottomMouse, BottomView, PopupResult};
use crate::rewrite::{Effect, Event};
use crate::tree::TreeResult;

pub(crate) const ESC_WINDOW: Duration = Duration::from_secs(1);

/// Writes `text` into the prompt on a line of its own, for a press made outside the chat. False, with
/// nothing written, while a question, a secret, a picker or a search takes what is typed.
pub fn add_to_prompt(app: &mut App, text: &str) -> bool {
    let held = app.composer.text();
    let covered = app.tree.is_some() || app.plan_tree.is_some() || app.bottom.is_some();
    if covered || app.composer.search_active() || app.composer.rewrite.locked(&held) {
        return false;
    }
    let gap = match held.is_empty() || held.ends_with(char::is_whitespace) {
        true => "",
        false => "\n",
    };
    app.bind_reply();
    app.recap.touch(app.clock.now());
    app.composer.suggest.cancel();
    app.composer.handle_paste(&[gap, text].concat());
    app.sync_assist();
    app.scheduler.request();
    true
}

pub fn handle_terminal_event(
    app: &mut App,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<Command>,
    ct_event: CtEvent,
) {
    app.bind_reply();
    if matches!(ct_event, CtEvent::Key(_) | CtEvent::Paste(_)) {
        app.recap.touch(app.clock.now());
    }
    match ct_event {
        CtEvent::Paste(text) => {
            if let Some(tree) = app.tree.as_mut() {
                tree.paste(&text);
            } else if let Some(view) = app.plan_tree.as_mut() {
                view.paste(&text);
            } else if let Some(bottom) = app.bottom.as_mut() {
                paste_into(bottom, &text);
            } else if !app.composer.search_active() {
                app.composer.suggest.cancel();
                let held = app.composer.text();
                if app.composer.rewrite.locked(&held) {
                } else if text.is_empty() {
                    attach_clipboard_image(app, false);
                } else {
                    app.composer.handle_paste(&text);
                }
                app.sync_assist();
            }
            app.scheduler.request();
        }
        CtEvent::Resize(cols, rows) => {
            app.width = usize::from(cols);
            let budget = crate::budget::card_rows(app.rows, false);
            app.set_rows(usize::from(rows));
            // Settled cards are sized by the height, so a height that moves the budget rebuilds.
            if crate::budget::card_rows(app.rows, false) != budget {
                app.reflow.schedule_debounced(None, Instant::now());
            }
            app.mark_orb_stale();
            app.scheduler.request();
        }
        CtEvent::Mouse(mouse) => {
            let event = match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    Some(BottomMouse::Down(mouse.column, mouse.row))
                }
                MouseEventKind::Moved => Some(BottomMouse::Moved(mouse.column, mouse.row)),
                MouseEventKind::ScrollUp => Some(BottomMouse::ScrollUp),
                MouseEventKind::ScrollDown => Some(BottomMouse::ScrollDown),
                _ => None,
            };
            if app.bottom_open() {
                let _ = app.hover_at(None);
                if let Some(event) = event {
                    app.handle_bottom_mouse(event);
                }
                return;
            }
            let moved = (mouse.kind == MouseEventKind::Moved).then_some((mouse.column, mouse.row));
            if let Some((x, y)) = moved {
                let close = app.close_rect.is_some_and(|rect| {
                    x >= rect.x && x < rect.right() && y >= rect.y && y < rect.bottom()
                });
                if close != app.hover_close {
                    app.set_hover_close(close);
                }
            }
            if app.hover_at(moved) {
                app.scheduler.request();
            }
            if let Some(BottomMouse::Down(x, y)) = event
                && app.close_rect.is_some_and(|rect| {
                    x >= rect.x && x < rect.right() && y >= rect.y && y < rect.bottom()
                })
            {
                app.dismiss_finished();
                app.scheduler.request();
            } else if let Some(BottomMouse::Down(x, y)) = event {
                if let Some(action) = app.offer_action_at(x, y) {
                    submit_line(
                        app,
                        cmd_tx,
                        crate::hits::offer_choice_text(&action),
                        Vec::new(),
                    );
                } else if let Some(action) = app.session_action_at(x, y) {
                    app.pending_open_session = Some(action);
                    app.scheduler.request();
                } else if app.tree.is_none()
                    && app.plan_tree.is_none()
                    && let Some(cell) = app.pane_row(y).flatten().map(|row| row.0)
                {
                    app.toggle_open(cell);
                }
            }
        }
        CtEvent::Key(key_event) if key_event.kind != KeyEventKind::Release => {
            yi_types::trace::key();
            let Some(key) = SingleKey::from_event(&key_event) else {
                return;
            };
            app.scheduler.request();
            if app.tree.is_some() {
                handle_tree_key(app, &key);
                return;
            }
            if app.plan_tree.is_some() {
                handle_plan_tree_key(app, &key);
                return;
            }
            if app.bottom.is_some() {
                handle_bottom_key(app, cmd_tx, &key);
                app.open_questions();
                return;
            }
            let ctx = EvalContext {
                input_empty: app.composer.is_empty(),
            };
            let held = app.composer.text();
            if app.composer.rewrite.locked(&held) {
                let key = KeyInput::Single(key);
                if let Some(action @ (Action::Submit | Action::Abort | Action::Quit)) =
                    app.keymap.resolve(&key, &ctx)
                {
                    handle_action(app, cmd_tx, action);
                }
                return;
            }
            if app.composer.search_active() {
                match app.keymap.resolve(&KeyInput::Single(key), &ctx) {
                    Some(
                        action @ (Action::HistorySearch
                        | Action::Submit
                        | Action::Abort
                        | Action::Quit),
                    ) => handle_action(app, cmd_tx, action),
                    Some(Action::HistoryPrev) => app.composer.search_older(),
                    Some(Action::HistoryNext) => app.composer.search_newer(),
                    Some(_) | None => app.composer.handle_search_key(key_event),
                }
                return;
            }
            if key_event.modifiers.contains(KeyModifiers::SUPER)
                && key.code == KeyCodeValue::Char('v')
            {
                attach_clipboard_image(app, true);
                return;
            }
            if app.suggest_key(&key, cmd_tx) {
                app.sync_assist();
                return;
            }
            match app.keymap.resolve(&KeyInput::Single(key), &ctx) {
                Some(action) => handle_action(app, cmd_tx, action),
                None => {
                    if bare(&key) && refuses_marker(&key) {
                        app.composer.refuse_marker();
                    }
                    if key.code == KeyCodeValue::PageDown
                        && app.follow() != yi_types::config::FollowMode::Slide
                    {
                        app.advance_follow(20);
                    } else if app.assist_key(&key)
                        || (accepts_marker(&key) && app.composer.take_marker())
                    {
                    } else if key.code == KeyCodeValue::Backspace
                        && !key.ctrl
                        && !key.alt
                        && !key_event.modifiers.contains(KeyModifiers::SUPER)
                    {
                        app.composer.backspace();
                    } else {
                        app.composer.input(key_event);
                        if key.code == KeyCodeValue::Space && !key.ctrl && !key.alt {
                            app.composer.autocorrect_after_space();
                        }
                        if key.code == KeyCodeValue::Char(':') && !key.ctrl && !key.alt {
                            app.composer.close_shortcode();
                        }
                    }
                }
            }
            app.sync_assist();
        }
        _ => {}
    }
}

fn paste_into(bottom: &mut Bottom, text: &str) {
    match bottom {
        Bottom::Approval(view, _) => view.paste(text),
        Bottom::Question(view) => view.paste(text),
        Bottom::Agents(popup) => popup.paste(text),
        Bottom::Pick(pick) => pick.paste(text),
        Bottom::Manage(page) => page.paste(text),
        Bottom::Quota(_) => {}
        Bottom::Model(popup) => popup.paste(text),
        Bottom::Theme(picker) => picker.list.paste(text),
        Bottom::Secret(view) => view.paste(text),
    }
}

pub(crate) fn handle_tree_key(app: &mut App, key: &SingleKey) {
    let Some(tree) = app.tree.as_mut() else {
        return;
    };
    match tree.handle_key(key) {
        TreeResult::Open => {}
        TreeResult::Close => app.tree = None,
        TreeResult::Rewind(id) => {
            app.tree = None;
            app.pending_rewind = Some(id);
        }
    }
}

pub(crate) fn handle_plan_tree_key(app: &mut App, key: &SingleKey) {
    let Some(view) = app.plan_tree.as_mut() else {
        return;
    };
    match view.handle_key(key) {
        PlanTreeResult::Open => {}
        PlanTreeResult::Close => app.plan_tree = None,
    }
}

pub(crate) fn handle_bottom_key(
    app: &mut App,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<Command>,
    key: &SingleKey,
) {
    if key.code == KeyCodeValue::Char('c')
        && key.ctrl
        && !matches!(app.bottom, Some(Bottom::Approval(..)))
    {
        app.leave_theme_list();
        app.bottom = None;
        return;
    }
    let Some(mut bottom) = app.bottom.take() else {
        return;
    };
    let result = match &mut bottom {
        Bottom::Approval(view, _) => view.handle_key(key),
        Bottom::Question(view) => view.handle_key(key),
        Bottom::Agents(popup) => popup.handle_key(key),
        Bottom::Pick(pick) => pick.handle_key(key),
        Bottom::Manage(page) => page.handle_key(key),
        Bottom::Quota(page) => BottomView::handle_key(page.as_mut(), key),
        Bottom::Model(popup) => popup.handle_key(key),
        Bottom::Theme(picker) => picker.list.handle_key(key),
        Bottom::Secret(view) => view.handle_key(key),
    };
    app.apply_bottom_result(Some(cmd_tx), bottom, result);
}

impl App {
    fn apply_bottom_result(
        &mut self,
        cmd_tx: Option<&tokio::sync::mpsc::UnboundedSender<Command>>,
        mut bottom: Bottom,
        result: PopupResult,
    ) {
        match result {
            PopupResult::Open => {
                if let Bottom::Theme(picker) = &mut bottom
                    && let Some(name) = picker
                        .list
                        .filtered()
                        .get(picker.list.selected)
                        .map(|name| String::from(*name))
                {
                    self.preview_theme(picker, &name);
                }
                self.bottom = Some(bottom);
            }
            PopupResult::Close => {
                self.bottom_rect = None;
                match bottom {
                    Bottom::Approval(view, reply) => {
                        let _ = reply.send(view.outcome.unwrap_or(AskChoice::Reject));
                    }
                    Bottom::Agents(popup) => {
                        if let Some(child) = popup.stop {
                            self.stop_child(&child);
                        }
                        self.resume_finished(self.clock.now());
                    }
                    Bottom::Pick(pick) => self.act_on_pick(pick.act),
                    Bottom::Manage(page) if page.is_busy() => {
                        self.bottom = Some(Bottom::Manage(page));
                    }
                    Bottom::Manage(_)
                    | Bottom::Question(_)
                    | Bottom::Quota(_)
                    | Bottom::Secret(_) => {}
                    Bottom::Model(popup) => {
                        if let Some((model, effort)) = popup.chosen {
                            self.select(model, effort);
                        }
                    }
                    Bottom::Theme(picker) => self.close_theme_list(&picker),
                }
            }
            PopupResult::Insert(text) => {
                self.bottom_rect = None;
                match bottom {
                    Bottom::Approval(view, reply) => {
                        let _ = reply.send(view.outcome.unwrap_or(AskChoice::Reject));
                    }
                    Bottom::Question(_) => {
                        if let Some(cmd_tx) = cmd_tx {
                            send_message(self, cmd_tx, text, Vec::new());
                        }
                    }
                    Bottom::Theme(mut picker) => self.commit_theme(&mut picker, text.trim()),
                    Bottom::Agents(_)
                    | Bottom::Pick(_)
                    | Bottom::Manage(_)
                    | Bottom::Model(_)
                    | Bottom::Quota(_)
                    | Bottom::Secret(_) => {}
                }
            }
        }
    }

    pub fn handle_bottom_mouse(&mut self, event: BottomMouse) -> bool {
        let Some(area) = self.bottom_rect else {
            return false;
        };
        let Some(mut bottom) = self.bottom.take() else {
            return false;
        };
        let Bottom::Model(popup) = &mut bottom else {
            self.bottom = Some(bottom);
            return true;
        };
        let result = popup.handle_mouse(event, area);
        self.apply_bottom_result(None, bottom, result);
        self.scheduler.request();
        true
    }
}

fn attach_clipboard_image(app: &mut App, say_none: bool) {
    if app.clip_read.is_some() {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let refused = tx.clone();
    let reading = std::thread::Builder::new().spawn(move || {
        let _ = tx.send(crate::clipboard::read_image());
    });
    if let Err(error) = reading {
        let _ = refused.send(Err(format!("the clipboard was not read: {error}")));
    }
    app.clip_read = Some((rx, say_none));
}

fn enter(app: &mut App, cmd_tx: &tokio::sync::mpsc::UnboundedSender<Command>) {
    let held = app.composer.text();
    // ponytail: a draft with a paste or an image goes as typed; rewrite around markers if asked.
    let eligible = app.reply_bound.is_none()
        && !app.composer.has_attachments()
        && matches!(slash_line(held.clone()), Slash::Prompt(_))
        && !held.trim().is_empty();
    match app.composer.rewrite.step(Event::Enter, &held, eligible) {
        Effect::Ask => {
            if let Some((ask, length)) = app.composer.rewrite.asking() {
                let draft = held;
                let _ = cmd_tx.send(Command::Rewrite { ask, length, draft });
            }
        }
        Effect::Hold => {}
        Effect::Send | Effect::Restore | Effect::Pass => {
            // Invariant: one too large for the daemon stays in the box, as it was typed.
            let over = app.pane.then(|| app.composer.size());
            if let Some(why) = over.and_then(yi_types::acp_app::over_line) {
                app.notice(why);
            } else if let Some((text, images)) = app.composer.take_message() {
                submit_line(app, cmd_tx, text, images);
            }
        }
    }
}

/// Invariant: Enter in the composer and in the `/` list both submit here, so `//word` prompts.
pub(crate) fn submit_line(
    app: &mut App,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<Command>,
    text: String,
    images: Vec<crate::clipboard::ClipImage>,
) {
    let text = match slash_line(text) {
        Slash::Command(command) => match yi_runtime::slash::split(&command) {
            ("learn", focus) => format!("{} {focus}", yi_runtime::slash::LEARN),
            _ => return handle_slash(app, cmd_tx, &command),
        },
        Slash::Prompt(text) => text,
    };
    if let Some(bound) = app.reply_bound.take() {
        app.reply_pick = None;
        let (child_id, question) = (bound.child_id, bound.question);
        let _ = cmd_tx.send(Command::Answer {
            child_id,
            question,
            text,
        });
        return;
    }
    send_message(app, cmd_tx, text, images);
}

/// Takes the newest queued message back out of the session's queue and into the box, where the
/// person edits it instead of recalling an older prompt; false when nothing is queued.
fn recall_queued(app: &mut App, cmd_tx: &tokio::sync::mpsc::UnboundedSender<Command>) -> bool {
    let Some(text) = app.steering.pop() else {
        return false;
    };
    app.awaited.retain(|sent| *sent != text);
    let _ = cmd_tx.send(Command::Unsteer(text.clone()));
    app.composer.set_text(&text);
    app.scheduler.request();
    true
}

fn send_message(
    app: &mut App,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<Command>,
    text: String,
    images: Vec<crate::clipboard::ClipImage>,
) {
    if app.follow() != yi_types::config::FollowMode::Slide {
        app.follow_bottom();
    }
    if app.running {
        app.steering.push(text.clone());
        let _ = cmd_tx.send(if images.is_empty() {
            Command::Steer(text)
        } else {
            Command::SteerImages(text, images)
        });
    } else {
        app.note_submission(&text);
        if app.condensing() {
            app.steering.push(text.clone());
        }
        let _ = cmd_tx.send(if images.is_empty() {
            Command::Prompt(text)
        } else {
            Command::PromptImages(text, images)
        });
    }
}

pub(crate) fn handle_action(
    app: &mut App,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<Command>,
    action: Action,
) {
    match action {
        Action::Submit => {
            if app.composer.search_active() {
                let _ = app.composer.accept_search();
                return;
            }
            match app.composer.enter_assist() {
                Some(true) => enter(app, cmd_tx),
                Some(false) => {}
                None if app.composer.take_marker() => {}
                None => enter(app, cmd_tx),
            }
        }
        Action::InsertNewline => app.composer.insert_newline(),
        Action::Abort => {
            if app.composer.dismiss_assist() {
                return;
            }
            if app.composer.refuse_marker() {
                return;
            }
            let held = app.composer.text();
            if app.composer.rewrite.step(Event::Escape, &held, false) == Effect::Restore {
                let typed = app.composer.rewrite.typed().map(str::to_owned);
                app.composer.set_text(&typed.unwrap_or(held));
                return;
            }
            handle_escape(app, cmd_tx);
        }
        Action::Quit => {
            if app.composer.cancel_search() {
                return;
            }
            if app.composer.dismiss_assist() {
                return;
            }
            let now = Instant::now();
            if !app.composer.textarea.is_empty() {
                app.composer.set_text("");
                return;
            }
            match app.ctrl_c_at {
                Some(at) if now.duration_since(at) < Duration::from_secs(1) => app.quit = true,
                _ => {
                    if app.running || app.asks > 0 {
                        let _ = cmd_tx.send(Command::Abort);
                        app.asks = 0;
                    }
                    app.ctrl_c_at = Some(now);
                }
            }
        }
        Action::HistoryPrev => {
            if app.composer.move_assist(false) || app.composer.move_row(true) {
                return;
            }
            if app.composer.is_empty() && recall_queued(app, cmd_tx) {
                return;
            }
            app.composer.history_prev();
        }
        Action::HistoryNext => {
            if app.composer.move_assist(true) || app.composer.move_row(false) {
                return;
            }
            app.composer.history_next();
        }
        Action::HistorySearch => app.composer.begin_search(),
        Action::PasteImage => attach_clipboard_image(app, true),
        Action::CycleRewrite => {
            let before = app.composer.rewrite.position();
            app.composer.rewrite.cycle();
            if let Some(length) = app
                .composer
                .rewrite
                .position()
                .filter(|now| Some(*now) != before)
            {
                let _ = cmd_tx.send(Command::RewriteLength(length));
            }
        }
        Action::ToggleExpand => app.cycle_mode(),
        Action::ToggleHud => app.hud_hidden = !app.hud_hidden,
        Action::ExternalEditor => app.pending_editor = true,
        Action::FocusChild if app.picks_agents() => {
            let mut pick = crate::pick::AgentPick::default();
            app.sync_pick(&mut pick);
            app.bottom = Some(Bottom::Pick(pick));
            app.scheduler.request();
        }
        Action::FocusChild => focus_move(app, FocusMove::Child),
        Action::FocusParent => focus_move(app, FocusMove::Parent),
        Action::FocusNextSibling => focus_move(app, FocusMove::Next),
        Action::FocusPrevSibling => focus_move(app, FocusMove::Prev),
        Action::RaiseEffort => app.step_effort(true),
        Action::LowerEffort => app.step_effort(false),
        Action::CycleModel => app.cycle_model(true),
        Action::CycleModelBack => app.cycle_model(false),
        Action::OpenModelPicker => app.open_model_picker(),
    }
}

enum Slash {
    Command(String),
    Prompt(String),
}

/// Invariant: `/word` is a command, a typo'd one included, and `//word` sends `/word` as a
/// prompt. A `/usr/...` path or a `/*` comment is no word, so it still prompts.
fn slash_line(text: String) -> Slash {
    fn head_of(rest: &str) -> &str {
        rest.split(char::is_whitespace).next().unwrap_or_default()
    }
    let word = |rest: &str| {
        let head = head_of(rest);
        !head.is_empty()
            && head
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
    };
    let prompt_name = |rest: &str| {
        let Some((server, name)) = head_of(rest).split_once(':') else {
            return false;
        };
        let ok = |part: &str| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        };
        ok(server) && ok(name)
    };
    match text.trim().strip_prefix('/') {
        Some(rest) if word(rest) || prompt_name(rest) => Slash::Command(rest.trim().to_owned()),
        Some(rest)
            if rest
                .strip_prefix('/')
                .is_some_and(|escaped| word(escaped) || prompt_name(escaped)) =>
        {
            Slash::Prompt(rest.to_owned())
        }
        _ => Slash::Prompt(text),
    }
}

pub(crate) fn handle_slash(
    app: &mut App,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<Command>,
    line: &str,
) {
    let (command, args) = yi_runtime::slash::split(line);
    match command {
        "new" => app.pending_new = true,
        "undo" => app.pending_undo = true,
        "quit" => app.quit = true,
        "tree" => app.pending_open_tree = true,
        "plantree" => app.pending_open_plan_tree = true,
        "editor" => app.pending_editor = true,
        "agents" => app.open_agents(),
        "mcp" | "plugins" if args.is_empty() => app.open_manage(command == "mcp"),
        "mcp" | "plugins" => app.pending_slash = Some(line.trim().to_owned()),
        other if other.contains(':') => app.pending_slash = Some(line.trim().to_owned()),
        "quota" => app.open_quota(args),
        "recap" => app.ask_recap(cmd_tx),
        "model" => app.open_model_picker(),
        "theme" => app.open_theme_list(),
        "secret" if args.is_empty() => app.commit_cell(&Cell::Notice {
            text: "usage: /secret <name>, for example /secret github.token".to_owned(),
        }),
        "secret" => match yi_types::secret::SecretName::parse(args) {
            Ok(name) => app.open_secret(name, cmd_tx.clone()),
            Err(reason) => app.commit_cell(&Cell::Notice { text: reason }),
        },
        "plan" | "goal" | "permissions" | "sessions" | "heartbeat" | "watch" | "todo" | "pin" => {
            app.pending_command = Some(if args.is_empty() {
                command.to_owned()
            } else {
                format!("{command} {args}")
            });
        }
        "advise" => {
            app.commit_cell(&Cell::Notice {
                text: "/advise: asking the advisor · esc twice stops it".to_owned(),
            });
            app.asks = app.asks.saturating_add(1);
            app.pending_slash = Some(line.trim().to_owned());
        }
        "compact" | "lanes" | "land" | "discard" | "pr" | "base" | "queue" | "local" | "host"
        | "update" | "reload" => {
            app.pending_slash = Some(line.trim().to_owned());
        }
        _ => app.commit_cell(&Cell::Notice {
            text: format!(
                "unknown command: /{command} · start the line with // to send it as a prompt"
            ),
        }),
    }
    app.scheduler.request();
}

pub(crate) fn handle_escape(app: &mut App, cmd_tx: &tokio::sync::mpsc::UnboundedSender<Command>) {
    if app.composer.cancel_search() {
        return;
    }
    let now = Instant::now();
    if app.reply_pick.take().is_some() {
        app.reply_bound = None;
        app.scheduler.request();
        return;
    }
    if app.focused.is_some() {
        set_focus(app, None);
        return;
    }
    if app.running || app.asks > 0 {
        if !app.steering.is_empty() {
            // Invariant: sent once; a habitual second Esc only arms, so it cannot stop the new turn.
            (app.esc_armed_at, app.steering) = (None, Vec::new());
            let _ = cmd_tx.send(Command::InterruptToSend);
            return;
        }
        match app.esc_armed_at {
            Some(at) if now.duration_since(at) < ESC_WINDOW => {
                let _ = cmd_tx.send(Command::Abort);
                (app.esc_armed_at, app.asks) = (None, 0);
            }
            _ => app.esc_armed_at = Some(now),
        }
        return;
    }
    if !app.composer.is_empty() {
        return;
    }
    match app.last_esc_at {
        Some(at) if now.duration_since(at) < Duration::from_millis(500) => {
            app.last_esc_at = None;
            app.pending_open_tree = true;
        }
        _ => app.last_esc_at = Some(now),
    }
}

fn accepts_marker(key: &SingleKey) -> bool {
    bare(key) && matches!(key.code, KeyCodeValue::Tab | KeyCodeValue::Right)
}

fn refuses_marker(key: &SingleKey) -> bool {
    matches!(
        key.code,
        KeyCodeValue::Left | KeyCodeValue::Backspace | KeyCodeValue::Delete
    )
}

fn bare(key: &SingleKey) -> bool {
    !key.ctrl && !key.alt && !key.shift
}
impl App {
    /// An open approval never takes it (closing it rejects the tool call); a closed box takes it
    /// when it holds any text, the one predicate [`Action::Quit`] clears on.
    pub fn takes_ctrl_c(&self) -> bool {
        match &self.bottom {
            Some(Bottom::Approval(..)) => false,
            Some(_) => true,
            None => !self.composer.textarea.is_empty(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Slash, enter, slash_line};
    use crate::app::{App, Command};

    /// Dies with a prompt of four large pictures kept for the next link and sent again at every
    /// one, or with the words and the pictures gone from the box.
    #[test]
    fn a_console_prompt_too_large_for_one_line_stays_in_the_box() {
        let theme = crate::colors::Theme::new(crate::colors::ColorTier::TrueColor, true);
        let options = crate::TuiOptions {
            model: crate::model::model_or_stub("faux", "faux-1"),
            session_name: String::new(),
            cwd: "/tmp".to_owned(),
            lane: None,
            context_window: 128_000,
            session_dir: String::new(),
            keys: Vec::new(),
            initial_prompt: None,
            pace: 0,
            follow: yi_types::config::FollowMode::default(),
            subagent_linger: std::time::Duration::from_secs(20),
            assist: None,
            start_notice: None,
        };
        let mut app = App::new(options, theme, crate::keymap::default_keymap(), 80);
        app.set_pane();
        let (tx, mut sent) = tokio::sync::mpsc::unbounded_channel();
        app.composer.set_text("größer, bitte ");
        for _ in 0..4 {
            app.composer.attach_image(crate::clipboard::ClipImage {
                mime_type: "image/png".to_owned(),
                data: "A".repeat(9_000_000),
            });
        }
        let typed = app.composer_text();
        enter(&mut app, &tx);
        assert!(sent.try_recv().is_err(), "it was sent");
        assert_eq!(app.composer_text(), typed);
        let why = "Not sent: this message is 34.4 MiB and one holds 32 MiB at most";
        assert!(
            matches!(app.history.last(), Some(crate::cell::Cell::Notice { text }) if text == why)
        );
        app.composer.backspace();
        enter(&mut app, &tx);
        assert!(
            matches!(sent.try_recv(), Ok(Command::PromptImages(text, images))
                if text.starts_with("größer") && images.len() == 3),
            "three fit"
        );
    }

    fn command(text: &str) -> Option<String> {
        match slash_line(text.to_owned()) {
            Slash::Command(command) => Some(command),
            Slash::Prompt(_) => None,
        }
    }

    #[test]
    fn a_server_prompt_line_is_a_command() {
        assert_eq!(
            command("/fixture:review path=src/app.ts"),
            Some("fixture:review path=src/app.ts".to_owned())
        );
        assert_eq!(command("/mcp"), Some("mcp".to_owned()));
    }

    #[test]
    fn an_escaped_server_prompt_is_sent_as_a_prompt() {
        assert!(
            matches!(slash_line("//fixture:review".to_owned()), Slash::Prompt(text) if text == "/fixture:review"),
            "an escaped prompt is not a command"
        );
    }

    #[test]
    fn a_path_or_a_second_colon_is_not_a_server_prompt() {
        assert!(matches!(
            slash_line("/usr/local".to_owned()),
            Slash::Prompt(_)
        ));
        assert!(matches!(
            slash_line("/one:two:three".to_owned()),
            Slash::Prompt(_)
        ));
    }
}
