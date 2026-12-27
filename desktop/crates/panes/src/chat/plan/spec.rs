//! The spec as a table: a row a request with its mark, its id and what its check looks at.

use rune::{El, col, row, text};
use yd_core::reduce::todos::{Mark, SpecCall, SpecRow};
use yd_ui::theme::look::colour;

use super::rows::BOLD;
use super::table::{Column, Look, Sheet};

pub fn look(mark: Mark) -> Look {
    match mark {
        Mark::Passed => Look::Passed,
        Mark::Failed => Look::Failed,
        Mark::Stale => Look::Stale,
        Mark::Unchecked | Mark::Metric => Look::Open,
    }
}

/// The mark the whole spec stands under, and the request to look at first.
pub fn first(record: &SpecCall) -> (Look, Option<&SpecRow>) {
    match (record.first(), record.stale) {
        (Some(row), _) => (look(record.mark(row)), Some(row)),
        (None, true) => (Look::Stale, None),
        (None, false) => (Look::Passed, None),
    }
}

/// The table alone: its header, a row a request, and why the last check did not run.
pub fn table(sheet: &Sheet, record: &SpecCall) -> El {
    let (tokens, key) = (sheet.tokens, sheet.key);
    let rows = record.rows.iter().map(|row| {
        let look = look(record.mark(row));
        let (id, failed) = (row.id.as_str(), look == Look::Failed);
        let place = format!("{key}.row.{id}");
        let ink = if look == Look::Stale {
            tokens.dim
        } else {
            tokens.fg
        };
        let request = sheet.words(row.text.clone(), look.bold(), ink);
        let check = |ink| sheet.words(row.check.clone().unwrap_or_default(), false, ink);
        let mark = (Column::Mark, look.mark(tokens));
        let number = sheet.figures(id);
        if !sheet.narrow() {
            let ink = if failed { tokens.fg } else { tokens.dim };
            let cells = vec![
                mark,
                (Column::Number, number),
                (Column::Words, request),
                (Column::Words, check(ink)),
            ];
            return sheet.row(place, look, cells);
        }
        let open = sheet.pressed.contains(&place) && row.check.is_some();
        let request = col().w_full().gap(4.0).child(request);
        let request = request.children(open.then(|| check(tokens.dim)));
        let cells = vec![mark, (Column::Words, request), (Column::Side, number)];
        let drawn = sheet.row(place.clone(), look, cells);
        match row.check.is_some() {
            true => sheet.pressable(drawn, place, id),
            false => drawn,
        }
    });
    let rows: Vec<El> = rows.chain(trouble(sheet, record)).collect();
    let titles = [
        (Column::Mark, ""),
        (Column::Number, ""),
        (Column::Words, "Request"),
        (Column::Words, "Check"),
    ];
    sheet.frame((!record.rows.is_empty()).then_some(&titles), rows)
}

fn trouble<'a>(sheet: &'a Sheet, record: &'a SpecCall) -> impl Iterator<Item = El> + 'a {
    record.trouble.iter().enumerate().map(|(n, why)| {
        let cells = vec![
            (Column::Mark, Look::Failed.mark(sheet.tokens)),
            (
                Column::Words,
                sheet.words(why.clone(), false, sheet.tokens.fg),
            ),
        ];
        sheet.row(format!("{}.trouble.{n}", sheet.key), Look::Open, cells)
    })
}

/// A call that is not the table's place: why the spec was turned down, else how it stood then.
pub fn look_again(sheet: &Sheet, record: &SpecCall) -> El {
    let (tokens, key) = (sheet.tokens, sheet.key);
    if record.rows.is_empty() {
        let title = text("Spec").font(BOLD).color(colour(tokens.fg));
        let title = row().h(24.0).center_y().child(title);
        let why = sheet.frame(None, trouble(sheet, record).collect());
        return col().key(key).w_full().child(title).child(why);
    }
    let (look, _) = first(record);
    let (passed, of) = record.count();
    row()
        .key(key)
        .w_full()
        .min_h(20.0)
        .gap(6.0)
        .center_y()
        .child(look.mark(tokens))
        .child(text("Spec").font(BOLD).color(colour(tokens.fg)))
        .child(sheet.figures(format!("{passed}/{of}")))
}
