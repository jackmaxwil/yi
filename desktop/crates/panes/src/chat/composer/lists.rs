//! The lists over the box, read from the draft's last word as the terminal reads its token
//! (`crates/tui/src/assist/pick.rs`): `$` skills, `:` emoji and addresses, and their frame.

use rune::{Cursor, El, ScrollSpec, TextStyle, Tx, col, el, row, text};
use yd_core::command::table::Route;
use yd_core::ids::PaneId;
use yd_core::msg::Msg;
use yd_core::reduce::state::{Skills, Wire};
use yd_core::reduce::step::commands::{LIMITS_CLOSE, SECRET_DROP, SKILLS_READ, WATCH_CLOSE};
use yd_core::tokens::Tokens;
use yd_core::wire::frame::Frame;
use yd_core::wire::request::AcpSkill;
use yd_ui::theme::look::{BODY, META, colour};
use yd_ui::theme::scale::{HIT, SEMIBOLD, touch};
use yd_ui::win::{Hub, Win, dispatch};

use super::{Send, shown};

use crate::chat::messages::line;
use crate::chat::read::{self, ABOVE};

/// The schemes the terminal lists, in its order.
const SCHEMES: [&str; 5] = ["history://", "yi://", "kernel://", "local://", "family://"];

/// One row: what it shows and what takes the word's place.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Row {
    label: String,
    detail: String,
    insert: String,
}

/// The rows the draft's last word opens, and the byte its word starts at.
fn rows(draft: &str, skills: &[AcpSkill]) -> Option<(usize, Vec<Row>)> {
    let start = word_start(draft);
    let word = draft.get(start..)?;
    let rows = match (word.strip_prefix('$'), word.strip_prefix(':')) {
        (Some(query), _) => skill_rows(query, skills),
        (_, Some(query)) if query.chars().count() >= 2 => emoji_rows(query),
        _ => scheme_rows(word),
    };
    (!rows.is_empty()).then_some((start, rows))
}

/// The byte the text's last whitespace-separated word starts at.
fn word_start(text: &str) -> usize {
    let last = text.char_indices().rev().find(|(_, c)| c.is_whitespace());
    last.map_or(0, |(at, c)| at.saturating_add(c.len_utf8()))
}

/// The skills whose name starts with the query, the exact one first: `$5` is a sum of money, so
/// Return sends it whatever skill has a 5 further on.
fn skill_rows(query: &str, skills: &[AcpSkill]) -> Vec<Row> {
    let starts = |skill: &&AcpSkill| skill.name.starts_with(query);
    let mut hits: Vec<&AcpSkill> = skills.iter().filter(starts).collect();
    hits.sort_by_key(|skill| skill.name != query);
    let rows = hits.into_iter().map(
        |AcpSkill {
             name, description, ..
         }| Row {
            label: format!("${name}"),
            detail: description.clone(),
            insert: format!("${name} "),
        },
    );
    rows.collect()
}

fn emoji_rows(query: &str) -> Vec<Row> {
    let hits = EMOJI.iter().filter(|(name, _)| name.starts_with(query));
    let hits = hits.filter(|_| !query.contains(':'));
    hits.map(|(name, emoji)| Row {
        label: format!(":{name}: {emoji}"),
        detail: String::new(),
        insert: (*emoji).to_owned(),
    })
    .collect()
}

/// Invariant: a scheme lists once its name is spelled up to a colon, so a prose word never opens one.
fn scheme_rows(word: &str) -> Vec<Row> {
    let Some((name, _)) = word.split_once(':') else {
        return Vec::new();
    };
    let spelled = |scheme: &&&str| {
        name.chars().count() >= 2
            && scheme.starts_with(name)
            && **scheme != word
            && (scheme.starts_with(word) || word == format!("{name}:"))
    };
    let hits = SCHEMES.iter().filter(spelled);
    hits.map(|scheme| Row {
        label: (*scheme).to_owned(),
        detail: String::new(),
        insert: (*scheme).to_owned(),
    })
    .collect()
}

/// Puts `insert` in place of the draft's last word, the caret after it.
fn take(win: &mut Win, pane: PaneId, start: usize, insert: &str) {
    let mut text = super::edit(win, pane)
        .text
        .get(..start)
        .unwrap_or_default()
        .to_owned();
    text.push_str(insert);
    super::put(win, pane, text);
}

/// The folder the words of `pane`'s box go to; none for an answer to a child.
fn folder(hub: &Hub, pane: PaneId, to: &Send) -> Option<String> {
    match to {
        Send::Prompt => Some(shown(hub, pane)?.cwd.clone()),
        Send::New(folder) => Some(folder.clone()),
        Send::Answer(_) => None,
    }
}

/// Return with a list open takes its first row, as the `@` and `/` lists do.
pub(super) fn enter(win: &mut Win, pane: PaneId, to: &Send) -> bool {
    let draft = super::edit(win, pane).text.clone();
    let skills = win.hub.try_borrow().ok().and_then(|hub| {
        let read = known(&hub.model.wire, &folder(&hub, pane, to)?)?;
        read.list.as_ref().ok().cloned()
    });
    let skills = skills.unwrap_or_default();
    let Some((start, rows)) = rows(&draft, &skills) else {
        return false;
    };
    let Some(first) = rows.first() else {
        return false;
    };
    take(win, pane, start, &first.insert);
    true
}

/// The emoji for a `:name:` just closed at the caret, as a byte range of the draft. Only a
/// whole word outside code is swapped, so `std::x::y`, `10:100:` and code keep their colons.
fn shortcode(draft: &str, caret: usize) -> Option<(usize, usize, &'static str)> {
    let before = draft.get(..caret)?;
    let after = draft.get(caret..)?;
    if after.chars().next().is_some_and(|c| !c.is_whitespace()) {
        return None;
    }
    let start = word_start(before);
    let word = before.get(start..)?;
    let name = word.strip_prefix(':')?.strip_suffix(':')?;
    if name.is_empty() || name.contains(':') || in_code(before.get(..start)?) {
        return None;
    }
    let emoji = EMOJI.iter().find(|(key, _)| *key == name)?.1;
    Some((start, caret, emoji))
}

/// Whether text that ends here sits in an open fence or an open inline span of code.
fn in_code(before: &str) -> bool {
    let fence = |l: &&str| l.trim_start().starts_with("```") || l.trim_start().starts_with("~~~");
    let fences = before.lines().filter(fence).count();
    let line = before.rsplit('\n').next().unwrap_or_default();
    fences % 2 == 1 || line.matches('`').count() % 2 == 1
}

/// After each change: a `:name:` the person just closed becomes its emoji.
pub(super) fn swap(win: &mut Win, pane: PaneId) {
    let draft = super::edit(win, pane);
    let caret = draft.focus;
    let Some((start, end, emoji)) = shortcode(&draft.text, caret) else {
        return;
    };
    let mut text = draft.text.clone();
    text.replace_range(start..end, emoji);
    draft.replace_text(text);
    draft.set_caret(start.saturating_add(emoji.len()));
}

/// The query of the `$` word a draft ends on.
fn naming(draft: &str) -> Option<&str> {
    draft.get(word_start(draft)..)?.strip_prefix('$')
}

/// After each change: a `$` just typed reads the skills of the folder the words go to, as does
/// one in a folder whose skills were not read.
pub(super) fn ask(win: &mut Win, pane: PaneId, to: &Send) {
    let draft = super::edit(win, pane).text.clone();
    let Some(query) = naming(&draft) else { return };
    let cwd = win.hub.try_borrow().ok().and_then(|hub| {
        let cwd = folder(&hub, pane, to)?;
        let known = known(&hub.model.wire, &cwd).is_some();
        (query.is_empty() || !known).then_some(cwd)
    });
    let run = cwd.and_then(|cwd| super::aimed(win, pane, &Send::New(cwd), SKILLS_READ, None));
    if let Some(run) = run {
        dispatch(win, Msg::Command(Route::Wire, run));
    }
}

/// The skills read for `cwd`, the folder a box's words go to.
pub fn known<'a>(wire: &'a Wire, cwd: &str) -> Option<&'a Skills> {
    wire.skills.as_ref().filter(|read| read.cwd == cwd)
}

/// How tall a row of a list over the box is: a finger's where one presses it.
pub(super) fn high(tokens: &Tokens) -> f32 {
    HIT.of(tokens).max(18.0)
}

/// How tall a list stands before it scrolls, so that it does not hide the chat: a finger's rows
/// are taller and stand over a keyboard.
fn tall(tokens: &Tokens) -> f32 {
    if touch(tokens) { 240.0 } else { 520.0 }
}

/// The frame of a list over the box, its first rows in view as it opens: [`above`] scrolls it.
pub(super) fn over(tokens: &Tokens, key: &str, rows: impl Iterator<Item = El>) -> El {
    let key = key.to_owned();
    let list = col().key(key.clone()).w_full().py(3.0).radius(6.0);
    list.fill(colour(tokens.raised))
        .children(rows)
        .on_mount(move |_: &mut Win, tx: &mut Tx| tx.scroll_key_to(key.clone(), 0.0))
}

/// `list` over a box that [`above`] does not stand over, as New chat's.
pub(super) fn alone(tokens: &Tokens, list: El) -> El {
    let room = col().w_full().max_h(tall(tokens)).shrink().min_h(0.0);
    room.child(list).scroll(ScrollSpec {
        stick_bottom: false,
    })
}

/// The frame of a card over the box, as tall as what it holds: [`above`] scrolls it.
pub(super) fn card(tokens: &Tokens, key: &str, title: String) -> El {
    let bold = TextStyle {
        weight: SEMIBOLD,
        ..BODY
    };
    let title = text(title).font(bold).color(colour(tokens.fg)).truncate();
    let card = col().key(key.to_owned()).w_full().px(10.0).py(10.0);
    card.gap(6.0)
        .radius(8.0)
        .fill(colour(tokens.raised))
        .child(title)
}

/// Brings the end of the card `key`, its button `last`, to the end of what is seen, as it opens
/// and at each later `stage` it is drawn anew in: what waits on the person stands under it.
pub(super) fn comes(key: &str, last: &str, pane: PaneId, stage: u8) -> El {
    let (top, last) = (format!("{key}.comes.{stage}"), format!("{key}.{last}"));
    let came = el().key(top.clone());
    came.absolute(0.0, 0.0)
        .size(0.0, 0.0)
        .on_mount(move |win: &mut Win, tx: &mut Tx| {
            if read::gives_way(win, tx, pane, stage) {
                return;
            }
            // Reached from the top, so that the card above its end is seen with it.
            tx.scroll_into_view(top.clone());
            tx.scroll_into_view(last.clone());
        })
}

/// All that stands above the box, in the one place that scrolls once the room is short, so that
/// the box never leaves: an open card and list, and under them the `asks` that wait on the person.
pub(crate) fn above(
    tokens: &Tokens,
    rest: Vec<El>,
    (cards, list): (Vec<El>, Option<El>),
    asks: Vec<El>,
) -> Option<El> {
    let open = !(cards.is_empty() && asks.is_empty());
    if rest.is_empty() && list.is_none() && !open {
        return None;
    }
    // A list is read from its first row, so what comes under it does not pull it along.
    let ends = open && list.is_none();
    let most = list.is_some().then(|| tall(tokens));
    let all = col().key(ABOVE).w_full().gap(8.0).shrink().min_h(0.0);
    let all = all.children(rest).children(cards);
    let all = all.children(list).children(asks);
    let all = most.into_iter().fold(all, El::max_h);
    Some(all.scroll(ScrollSpec { stick_bottom: ends }))
}

/// Closes the card open over `pane`'s box; false when none is.
pub(super) fn close(win: &mut Win, pane: PaneId) -> bool {
    let open = win.hub.try_borrow().ok().and_then(|hub| {
        let (wire, on) = (&hub.model.wire, &shown(&hub, pane)?.id);
        let secret = wire.secret.as_ref().map(|card| (&card.thread, SECRET_DROP));
        let limits = wire
            .limits
            .as_ref()
            .map(|card| (&card.thread, LIMITS_CLOSE));
        let watching = wire
            .watching
            .as_ref()
            .map(|card| (&card.thread, WATCH_CLOSE));
        let open = [secret, limits, watching].into_iter().flatten();
        open.into_iter()
            .find(|(of, _)| *of == on)
            .map(|(_, close)| close)
    });
    let run = open.and_then(|close| super::thread_run(win, pane, close, None));
    let Some(run) = run else { return false };
    dispatch(win, Msg::Command(Route::Wire, run));
    true
}

/// The list over the composer: each row a press that takes it; Return takes the first.
pub(super) fn menu(
    tokens: &Tokens,
    key: &str,
    pane: PaneId,
    draft: &str,
    skills: Option<&Skills>,
) -> Option<El> {
    let key = format!("{key}.composer.picks");
    let list = match skills.map(|read| &read.list) {
        Some(Ok(list)) => list.as_slice(),
        Some(Err(why)) if naming(draft).is_some() => {
            let said = text(why.clone()).font(META).color(colour(tokens.dim));
            let said = said.key(format!("{key}.refused")).wrap();
            return Some(over(tokens, &key, std::iter::once(said)).px(8.0));
        }
        _ => &[],
    };
    let cut = skills.filter(|read| read.more > 0 && naming(draft).is_some());
    let cut = cut.map(|read| {
        let kept = list.len();
        let total = u64::try_from(kept)
            .unwrap_or(u64::MAX)
            .saturating_add(read.more);
        let told = format!(
            "[… {kept} of {total} skills: Yi lists so many at most; type the whole name of another]"
        );
        let told = text(told).font(META).color(colour(tokens.faint));
        told.key(format!("{key}.cut")).px(8.0).wrap()
    });
    let Some((start, found)) = rows(draft, list) else {
        // The name typed may be one of those left out, so the cut is said over no row too.
        return cut.map(|cut| over(tokens, &key, std::iter::once(cut)));
    };
    let rows = (found.into_iter().enumerate()).map(|(n, found)| {
        let Row {
            label,
            detail,
            insert,
        } = found;
        let named = text(line(&label, 120)).font(META).color(colour(tokens.fg));
        let what = (!detail.is_empty()).then(|| {
            let what = text(line(&detail, 160))
                .font(META)
                .color(colour(tokens.dim));
            what.truncate().min_w(0.0).grow(1.0)
        });
        row()
            .key(format!("{key}.{n}"))
            .w_full()
            .h(high(tokens))
            .px(8.0)
            .gap(10.0)
            .center_y()
            .cursor(Cursor::Pointer)
            .label(format!("Insert {label}"))
            .child(named)
            .children(what)
            .on_press(move |win: &mut Win| take(win, pane, start, &insert))
    });
    Some(over(tokens, &key, cut.into_iter().chain(rows)))
}

/// The mockup's chat with a `$` typed, over the skills a real server listed.
pub(crate) fn scene(hub: &mut Hub) {
    const REPLIES: &str =
        include_str!("../../../../../../crates/types/tests/fixtures/acp/apps/skills-v1.jsonl");
    crate::chat::pane::scenes::drafted(hub, "Ship it with $");
    let reply = Frame::decode(REPLIES.lines().nth(1).unwrap_or_default().as_bytes());
    let wire = &mut hub.model.wire;
    let cwd = wire
        .threads
        .values()
        .next()
        .map(|thread| thread.cwd.clone());
    if let (
        Ok(Frame::Reply {
            result: Ok(said), ..
        }),
        Some(cwd),
    ) = (reply, cwd)
    {
        wire.skills = Some(Skills::of(cwd, said));
    }
}

/// The terminal's table, in its order.
const EMOJI: &[(&str, &str)] = &[
    ("joy", "😂"),
    ("smile", "😄"),
    ("grin", "😁"),
    ("wink", "😉"),
    ("sob", "😭"),
    ("heart", "❤️"),
    ("thumbsup", "👍"),
    ("thumbsdown", "👎"),
    ("fire", "🔥"),
    ("rocket", "🚀"),
    ("eyes", "👀"),
    ("tada", "🎉"),
    ("check", "✅"),
    ("x", "❌"),
    ("warning", "⚠️"),
    ("star", "⭐"),
    ("wave", "👋"),
    ("clap", "👏"),
    ("ok_hand", "👌"),
    ("100", "💯"),
    ("thinking", "🤔"),
    ("sparkles", "✨"),
    ("zap", "⚡"),
    ("bug", "🐛"),
    ("memo", "📝"),
    ("bulb", "💡"),
];

#[cfg(test)]
mod tests {
    use std::error::Error;

    use rune::{Env, Runtime, col, el};
    use yd_core::tokens::Tokens;

    use super::{ABOVE, AcpSkill, above, rows, shortcode};

    fn labels(draft: &str) -> Vec<String> {
        rows(draft, &[]).map_or_else(Vec::new, |(_, rows)| {
            rows.into_iter().map(|r| r.label).collect()
        })
    }

    #[test]
    fn two_letters_after_a_colon_list_the_emoji_they_start() {
        assert_eq!(
            labels("ship it :th"),
            [":thumbsup: 👍", ":thumbsdown: 👎", ":thinking: 🤔"]
        );
        assert_eq!(
            labels("ship it :t"),
            Vec::<String>::new(),
            "one letter lists nothing"
        );
        assert_eq!(
            labels("ship it :th "),
            Vec::<String>::new(),
            "a space closes the word"
        );
        assert_eq!(
            rows("é :fi", &[]).map(|(at, _)| at),
            Some(3),
            "a byte, past a two-byte char"
        );
    }

    #[test]
    fn a_dollar_lists_the_skills_the_exact_name_first_then_those_it_starts() {
        let skills = ["pre-deploy", "deploy-api", "deploy", "réviser"].map(|name| AcpSkill {
            name: name.to_owned(),
            ..AcpSkill::default()
        });
        let named = |draft: &str| {
            let rows = rows(draft, &skills)
                .map(|(_, rows)| rows)
                .unwrap_or_default();
            rows.into_iter().map(|row| row.insert).collect::<Vec<_>>()
        };
        assert_eq!(named("use $deploy"), ["$deploy ", "$deploy-api "]);
        assert_eq!(named("$").len(), 4, "a bare sign lists them all");
        assert_eq!(named("$ré"), ["$réviser "]);
        assert_eq!(named("it costs $5"), Vec::<String>::new());
        assert_eq!(named("$deploy "), Vec::<String>::new());
        assert_eq!(named("US$deploy"), Vec::<String>::new());
    }

    #[test]
    fn a_scheme_lists_once_its_name_is_spelled_to_a_colon() {
        assert_eq!(labels("read yi:"), ["yi://"]);
        assert_eq!(
            labels("read ker:"),
            ["kernel://"],
            "a name and a colon list its scheme"
        );
        assert_eq!(
            labels("read k:"),
            Vec::<String>::new(),
            "one letter names none"
        );
        assert_eq!(labels("read kernel:/"), ["kernel://"]);
        assert_eq!(
            labels("read yi://"),
            Vec::<String>::new(),
            "spelled out lists nothing"
        );
        assert_eq!(labels("note: the plan"), Vec::<String>::new());
    }

    #[test]
    fn a_closed_shortcode_becomes_its_emoji_outside_code() {
        let at = |draft: &str| shortcode(draft, draft.len());
        assert_eq!(at("nice :tada:"), Some((5, 11, "🎉")));
        assert_eq!(at("std::x::y:"), None);
        assert_eq!(at("10:100:"), None);
        assert_eq!(at("see `:tada:"), None, "inside inline code");
        assert_eq!(at("```\n:tada:"), None, "inside a fence");
        assert_eq!(at(":nosuch:"), None);
        assert_eq!(shortcode(":tada:x", 6), None, "half a word");
    }

    /// Dies with what stands over the box not open on its end once a card or an ask waits
    /// there, or pulled to it with nothing open, or from under a list being read.
    #[test]
    fn only_a_card_or_an_ask_is_opened_at_its_end() -> Result<(), Box<dyn Error>> {
        for (open, ends) in ["none", "card", "ask", "list, ask"].into_iter().zip([
            [true, false],
            [false, true],
            [false, true],
            [true, false],
        ]) {
            let view = |open: &&str, _: &mut rune::Cx<&str>| {
                let part = |key: &str| el().key(key).w_full().h(300.0);
                let only = |key: &str| open.contains(key).then(|| part(key));
                let cards = only("card").into_iter().collect();
                let asks = only("ask").into_iter().collect();
                let tokens = &Tokens::default();
                let over = above(tokens, vec![part("rest")], (cards, only("list")), asks);
                col().w(200.0).h(100.0).children(over)
            };
            let mut runtime = Runtime::new(open, view, (200.0, 100.0), Env::new(true, 1.0));
            runtime.frame(0.0);
            runtime.frame(1.0 / 60.0);
            let all = runtime.elements();
            let find = |key: &str| all.iter().find(|e| e.key.as_deref() == Some(key));
            let over = find(ABOVE).ok_or("no scroller")?;
            let parts = all.iter().filter(|e| e.rect[3] == 300.0);
            let parts: Vec<_> = parts.collect();
            let (first, last) = (parts.first(), parts.last());
            let (first, last) = (first.ok_or("none")?, last.ok_or("none")?);
            let end = over.rect[1] + over.rect[3];
            let at = [first.rect[1] >= over.rect[1], last.rect[1] + 300.0 <= end];
            assert_eq!(at, ends, "{open}");
        }
        Ok(())
    }
}
