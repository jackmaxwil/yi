//! What stands over the reply box and in the side column: the goal, and a line each for the
//! spec and the TODO list, which a press opens to their tables.

use rune::{El, row, text};
use yd_core::reduce::threads::Thread;
use yd_core::tokens::Tokens;
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{LABEL, colour};
use yd_ui::win::field;

use super::rows::BOLD;
use super::table::{Look, Sheet};
use super::{spec, todo};
use crate::chat::pane::Chat;

/// The thread's goal over its plan, as the terminal heads its plan panel: the objective, its
/// state, and the tokens spent of a budget it has.
pub fn goal(tokens: &Tokens, key: &str, thread: &Thread) -> Option<El> {
    let goal = thread.work.goal.as_deref()?;
    let mut words = format!(
        "Goal {} · {}",
        crate::chat::messages::line(&goal.objective, 200),
        goal.status.as_str()
    );
    if let Some(budget) = goal.token_budget {
        words.push_str(&format!(
            " · {}k/{}k",
            goal.tokens_used / 1000,
            budget / 1000
        ));
    }
    Some(
        text(words)
            .key(format!("{key}.goal"))
            .font(BOLD)
            .color(colour(tokens.accent))
            .truncate(),
    )
}

/// The lines over the reply box, each while its table still has something open.
pub fn resting(pane: &PaneCx, key: &str, thread: &Thread) -> Vec<El> {
    let (tokens, now) = (&pane.model().tokens, pane.model().now);
    let pressed = pane.state::<Chat>().map(|chat| chat.resting.as_slice());
    let keys = [format!("{key}.rest.spec"), format!("{key}.rest.todo")];
    let [spec, todo] = keys.each_ref().map(|key| Sheet {
        key,
        pane: pane.pane,
        tokens,
        pressed: pressed.unwrap_or_default(),
    });
    let record = thread.transcript.spec().filter(|record| !record.whole());
    let spec = record.map(|record| {
        let beads = record.rows.iter().filter(|row| !row.metric);
        let beads = beads.map(|row| spec::look(record.mark(row))).collect();
        let (look, first) = spec::first(&record);
        let words = first.map_or_else(|| "Stale".to_owned(), |row| row.text.clone());
        let title = ("Spec", record.count());
        spec.resting(title, beads, Some((look, words)), || {
            spec::table(&spec, &record)
        })
    });
    let todo = thread.work.open().and(thread.work.count()).map(|count| {
        let edits = pane.edits;
        let edit = edits.and_then(|edits| edits.get(&field(pane.pane, todo::ANSWER)));
        let first = todo::first(thread);
        todo.resting(("TODO", count), todo::beads(thread), first, || {
            todo::table(todo, thread, now, edit).0
        })
    });
    spec.into_iter().chain(todo).collect()
}

/// The side column's line each: how the table stands, its name and its count.
pub fn side(tokens: &Tokens, key: &str, thread: &Thread) -> Vec<El> {
    let line = |part: &str, look: Look, word: &str, (done, of): (usize, usize)| {
        row()
            .key(format!("{key}.environment.{part}"))
            .w_full()
            .h(tokens.row)
            .px(tokens.gutter)
            .gap(6.0)
            .center_y()
            .child(look.mark(tokens))
            .child(text(word.to_owned()).font(BOLD).color(colour(tokens.fg)))
            .child(
                text(format!("{done}/{of}"))
                    .font(LABEL)
                    .color(colour(tokens.dim)),
            )
    };
    let record = thread.transcript.spec();
    let spec = record.map(|record| line("spec", spec::first(&record).0, "Spec", record.count()));
    let todo = thread.work.count().map(|count| {
        let look = match todo::first(thread) {
            Some((look, _)) => look,
            None if thread.work.open().is_none() => Look::Passed,
            None => Look::Open,
        };
        line("todo", look, "TODO", count)
    });
    spec.into_iter().chain(todo).collect()
}
