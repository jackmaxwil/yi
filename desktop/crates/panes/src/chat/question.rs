//! The card an `ask_user` call that ended the turn puts over the composer, as the terminal's
//! does: one question at a time, a button an option, and the answers sent as the next prompt.

use rune::{El, Key, KeyEvent, TextStyle, Tx, col, row, text};
use yd_core::ids::PaneId;
use yd_core::reduce::threads::{Run, Thread};
use yd_core::reduce::turns::{CallId, ToolState};
use yd_core::tokens::Tokens;
use yd_ui::kit::button::{Button, wrapping};
use yd_ui::theme::look::{BODY, META, colour};
use yd_ui::theme::scale::{RADIUS_CARD, SEMIBOLD, SOFT};
use yd_ui::win::Win;

use crate::chat::composer;
use crate::chat::messages::{clean, line};
use crate::chat::pane::{Chat, chat_mut};
use crate::chat::read;

/// The terminal's words for a skip, so the model reads the same thing from either.
const SKIPPED: &str = "Skip: go with your recommendation and say which.";
/// Characters of a question the card draws, as many as of a command.
const MAX_PROMPT: usize = 2_000;
/// The room what an answer means takes beside its button; with less it stands under it.
const ABOUT_MIN: f32 = 150.0;
const KIND: TextStyle = TextStyle::new(9.5, SEMIBOLD).lh(14.0).tracking(0.57);

/// One question the model asked, and the options it offered with what each costs or buys.
#[derive(Debug, Clone, PartialEq)]
pub struct Asked {
    pub call: CallId,
    pub prompt: String,
    pub options: Vec<(String, Option<String>)>,
}

/// The `ask_user` calls the newest turn ended on; none once a prompt opened another turn.
pub fn waiting(thread: &Thread) -> Vec<Asked> {
    let transcript = &thread.transcript;
    let Some(turn) = transcript.turns().last().copied() else {
        return Vec::new();
    };
    if turn.ended.is_none() || matches!(thread.state, Run::Running | Run::NeedsYou) {
        return Vec::new();
    }
    let messages = transcript.messages.iter().skip(turn.first).take(turn.len);
    let calls = messages.flat_map(|message| message.calls());
    let calls = calls.filter_map(|id| transcript.tools.get(id));
    calls
        .filter(|call| call.name == "ask_user" && call.state == ToolState::Done)
        .filter_map(|call| {
            let text = |said: Option<&str>| {
                let said = said?.trim();
                (!said.is_empty()).then(|| said.to_owned())
            };
            let prompt = text(call.args.get("question").and_then(|v| v.as_str()))?;
            let offered = call.args.get("options").and_then(|v| v.as_array());
            let options = offered.into_iter().flatten().filter_map(|option| {
                let named = |key: &str| text(option.get(key).and_then(|v| v.as_str()));
                let label = text(option.as_str()).or_else(|| named("label"))?;
                Some((label, named("description")))
            });
            Some(Asked {
                call: call.id.clone(),
                prompt,
                options: options.collect(),
            })
        })
        .collect()
}

/// Records `answer` to the question on the card; the last one sends every answer as one
/// prompt, `question → answer` a line when there were several.
fn answer(win: &mut Win, pane: PaneId, asked: &[Asked], answer: String) {
    let mut reply = None;
    chat_mut(win, pane, |chat| {
        chat.answers
            .retain(|(call, _)| asked.iter().any(|a| a.call == *call));
        let Some(open) = asked
            .iter()
            .find(|a| !chat.answers.iter().any(|(c, _)| *c == a.call))
        else {
            return;
        };
        chat.answers.push((open.call.clone(), answer.clone()));
        if chat.answers.len() < asked.len() {
            return;
        }
        let said = |a: &Asked| chat.answers.iter().find(|(c, _)| *c == a.call);
        let lines: Vec<String> = match asked {
            [_] => vec![answer.clone()],
            many => many
                .iter()
                .filter_map(|a| Some(format!("{} → {}", a.prompt, said(a)?.1)))
                .collect(),
        };
        reply = Some(lines.join("\n"));
        (chat.answers, chat.earlier) = (Vec::new(), Vec::new());
    });
    if let Some(reply) = reply {
        composer::reply(win, pane, &reply);
    }
}

/// Opens the question before the one on the card, its answer kept to be read there.
fn back(win: &mut Win, pane: PaneId) {
    chat_mut(win, pane, |chat| {
        if let Some(last) = chat.answers.pop() {
            chat.earlier.retain(|(call, _)| *call != last.0);
            chat.earlier.push(last);
        }
    });
}

/// The answers given here, those gone back over too, when the chat went on without them, as when
/// another device answered: a later message is in the thread, and these went nowhere.
fn unsent<'a>(thread: &Thread, chat: &'a Chat) -> Option<Vec<&'a str>> {
    let transcript = &thread.transcript;
    let mut given: Vec<_> = chat.answers.iter().collect();
    let back = chat.earlier.iter().rev();
    given.extend(back.filter(|(call, _)| !chat.answers.iter().any(|(c, _)| c == call)));
    let first = &given.first()?.0;
    let last = transcript.turns().last().copied()?;
    let mut newest = transcript.messages.iter().skip(last.first).take(last.len);
    let open = newest.any(|message| message.calls().any(|call| call == first.as_str()));
    let gone = transcript.tools.contains_key(first) && !open;
    gone.then(|| given.iter().map(|(_, said)| said.as_str()).collect())
}

/// Says that the chat went on without the answers given here, with this device's own answers to keep.
fn missed(tokens: &Tokens, key_root: &str, pane: PaneId, said: &[&str]) -> El {
    let (key, words) = (format!("{key_root}.question.missed"), said.join("\n"));
    let shut = |win: &mut Win, pane| {
        chat_mut(win, pane, |chat| {
            (chat.answers, chat.earlier) = (Vec::new(), Vec::new());
        });
    };
    let told = format!(
        "Another message, perhaps from another device, went in before you finished, so these answers were not sent: {}",
        said.join(" · ")
    );
    let keep = wrapping(tokens, Button::Plain, "Put them in the box", None)
        .key(format!("{key}.keep"))
        .on_press(move |win: &mut Win| {
            let draft = composer::edit(win, pane).text.clone();
            let sep = if draft.is_empty() { "" } else { "\n" };
            composer::put(win, pane, [draft.as_str(), sep, words.as_str()].concat());
            shut(win, pane);
        });
    let drop = wrapping(tokens, Button::Ghost, "Dismiss", None)
        .key(format!("{key}.drop"))
        .on_press(move |win: &mut Win| shut(win, pane));
    let told = text(told).font(BODY).color(colour(tokens.fg));
    let told = told.wrap_anywhere();
    frame(tokens, key).child(told).child(
        row()
            .w_full()
            .flex_wrap()
            .gaps(4.0, 8.0)
            .children([keep, drop]),
    )
}

fn frame(tokens: &Tokens, key: String) -> El {
    col()
        .key(key)
        .w_full()
        .gap(6.0)
        .pl(11.0)
        .pr(7.0)
        .py(7.0)
        .radius(RADIUS_CARD.of(tokens))
        .fill(colour(SOFT.of(tokens)))
        .border_sides([0.0, 0.0, 0.0, 3.0], colour(tokens.need))
}

/// Takes the words sent from the box as the answer to the question on the card, while several wait;
/// false when they are the reply themselves, or while the card shows unsent answers over it.
pub(super) fn typed(win: &mut Win, pane: PaneId, words: &str) -> bool {
    let asked = win.hub.try_borrow().ok().and_then(|hub| {
        let thread = crate::chat::pane::shown(&hub, pane)?;
        let chat = hub.panes.get::<Chat>(Some(pane));
        let missed = chat.is_some_and(|chat| unsent(thread, chat).is_some());
        (!missed).then(|| waiting(thread))
    });
    let Some(asked) = asked.filter(|asked| asked.len() > 1) else {
        return false;
    };
    answer(win, pane, &asked, words.to_owned());
    true
}

/// The question on the card: the first not yet answered.
fn open<'a>(asked: &'a [Asked], chat: Option<&Chat>) -> Option<(usize, &'a Asked)> {
    let answered = chat.map_or(&[][..], |chat| &chat.answers);
    let mut asked = asked.iter().enumerate();
    asked.find(|(_, a)| !answered.iter().any(|(call, _)| *call == a.call))
}

/// Whether the words in the box would answer a question that was not read yet, which is brought
/// into view instead, down to its first answer. A slash line answers none.
pub(super) fn unread(win: &mut Win, tx: &mut Tx, pane: PaneId) -> bool {
    let words = composer::edit(win, pane).text.trim_start().to_owned();
    let open = win.hub.try_borrow().ok().and_then(|hub| {
        let asked = waiting(crate::chat::pane::shown(&hub, pane)?);
        let (_, open) = open(&asked, hub.panes.get::<Chat>(Some(pane)))?;
        let first = if open.options.is_empty() {
            "skip"
        } else {
            "option.1"
        };
        Some((open.call.clone(), first))
    });
    let open = open.filter(|_| !words.starts_with('/') || words.starts_with("//"));
    open.is_some_and(|(call, first)| {
        // The Send button is a button: words it sends answer a question that is cut.
        let pressed = !tx.by_keys();
        read::may_answer(win, tx, pane, call.as_str(), first, pressed) == Some(false)
    })
}

/// A digit picks its option, `s` skips, as on the terminal's card, once the question was read.
fn key(
    win: &mut Win,
    tx: &mut Tx,
    pane: PaneId,
    asked: &[Asked],
    open: &Asked,
    event: &KeyEvent,
) -> bool {
    let Key::Text(typed) = &event.key else {
        return false;
    };
    if event.mods.cmd || event.mods.ctrl {
        return false;
    }
    let (picked, button) = match typed.as_str() {
        "s" => (SKIPPED.to_owned(), "skip".to_owned()),
        digit => {
            let nth = digit.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
            match nth.and_then(|n| open.options.get(n)) {
                Some((label, _)) => (label.clone(), format!("option.{digit}")),
                None => return false,
            }
        }
    };
    let no = button == "skip";
    if read::may_answer(win, tx, pane, open.call.as_str(), &button, no) == Some(true) {
        answer(win, pane, asked, picked);
    }
    true
}

/// The card for the first question not yet answered, or for the answers another device made
/// useless; none while nothing waits.
pub fn card(
    tokens: &Tokens,
    key_root: &str,
    pane: PaneId,
    thread: &Thread,
    chat: Option<&Chat>,
) -> Option<El> {
    if let Some(said) = chat.and_then(|chat| unsent(thread, chat)) {
        return Some(missed(tokens, key_root, pane, &said));
    }
    let asked = waiting(thread);
    let earlier = chat.map_or(&[][..], |chat| &chat.earlier);
    let (at, open) = open(&asked, chat)?;
    let open = open.clone();
    let card = format!("{key_root}.question");
    let id = open.call.clone();
    let id = id.as_str();
    let mut head = String::from("QUESTION");
    if asked.len() > 1 {
        head.push_str(&format!(" · {} of {}", at.saturating_add(1), asked.len()));
    }
    let options: Vec<El> = (1_usize..)
        .zip(&open.options)
        .map(|(n, (label, about))| {
            let (all, said) = (asked.clone(), label.clone());
            let button = wrapping(
                tokens,
                Button::Plain,
                &format!("{n}  {}", line(label, 80)),
                None,
            )
            .key(format!("{card}.option.{n}"))
            .label(format!("Answer {label}"))
            .on_press(move |win: &mut Win| answer(win, pane, &all, said.clone()));
            let button = read::button(button, pane, id, &format!("option.{n}"));
            let about = about.as_ref().map(|about| {
                text(line(about, 200))
                    .font(META)
                    .color(colour(tokens.dim))
                    .wrap_anywhere()
                    .grow(1.0)
                    .flex_basis(ABOUT_MIN)
                    .min_w(0.0)
            });
            row()
                .w_full()
                .flex_wrap()
                .gaps(2.0, 8.0)
                .center_y()
                .child(button)
                .children(about)
        })
        .collect();
    let skip = {
        let all = asked.clone();
        let skip = wrapping(tokens, Button::Ghost, "s  Skip", None)
            .key(format!("{card}.skip"))
            .on_press(move |win: &mut Win| answer(win, pane, &all, SKIPPED.to_owned()));
        read::button(skip, pane, id, "skip")
    };
    let before = (at > 0).then(|| {
        wrapping(tokens, Button::Ghost, "‹ Back", None)
            .key(format!("{card}.back"))
            .label("Back to the question before")
            .on_press(move |win: &mut Win| back(win, pane))
    });
    let was = earlier.iter().find(|(call, _)| *call == open.call);
    let was = was.map(|(_, said)| {
        let (all, again) = (asked.clone(), said.clone());
        let words = text(format!("You answered: {said}"))
            .key(format!("{card}.was"))
            .font(META)
            .color(colour(tokens.fg));
        let keep = wrapping(tokens, Button::Plain, "Keep it", None)
            .key(format!("{card}.keep"))
            .on_press(move |win: &mut Win| answer(win, pane, &all, again.clone()));
        let words = words.wrap_anywhere().grow(1.0).min_w(0.0);
        let was = row().w_full().flex_wrap().gaps(4.0, 8.0).center_y();
        was.child(words.flex_basis(ABOUT_MIN)).child(keep)
    });
    let (prompt, total) = clean(&open.prompt, MAX_PROMPT);
    let cut = (total > MAX_PROMPT).then(|| read::notice(tokens, &card, (MAX_PROMPT, total)));
    // Wrapped, as in a narrow pane a button beside the words is left no width at all.
    let foot = row().w_full().flex_wrap().gaps(4.0, 8.0).center_y();
    let foot = foot.children(before).child(skip).child(
        text("or type your own answer below")
            .font(META)
            .color(colour(tokens.faint))
            .wrap_anywhere(),
    );
    let keyed = (asked, open.clone());
    Some(
        frame(tokens, card.clone())
            .focusable(true)
            .on_key(move |win: &mut Win, event: &KeyEvent, tx: &mut Tx| {
                key(win, tx, pane, &keyed.0, &keyed.1, event)
            })
            .child(text(head).font(KIND).color(colour(tokens.dim)))
            .child(
                col()
                    .w_full()
                    .child(read::first(pane, &card, id, (BODY.line_height, f32::MAX)))
                    .child(read::words(
                        text(prompt)
                            .key(format!("{card}.prompt"))
                            .font(BODY)
                            .color(colour(tokens.fg))
                            .wrap_anywhere(),
                        pane,
                        &card,
                        id,
                        (&open.prompt, cut.is_some()),
                    )),
            )
            .children(cut)
            .children(was)
            .child(
                // The next question's buttons are new ones, seen from the start.
                col()
                    .key(format!("{card}.{id}.answers"))
                    .w_full()
                    .gap(6.0)
                    .children(options)
                    .child(foot),
            ),
    )
}
