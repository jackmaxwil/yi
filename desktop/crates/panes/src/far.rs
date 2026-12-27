//! Whose a pane's rows are when the host is another machine: its name, and what its feed left
//! out or had nothing to show of, carried in one note row.

use std::borrow::Cow;

use rune::{El, row, text};
use yd_core::feed::Table;
use yd_core::ids::RowId;
use yd_core::model::Model;
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{META, colour};

/// The one row a far source adds to a feed to say what it left out or why it has nothing: its
/// `say` cell is the sentence. No list shows it as a row.
pub const NOTE: &str = "far:note";

/// The name of the host the model is joined to; none on this machine's own daemon.
pub fn host(model: &Model) -> Option<&str> {
    model.wire.far.as_deref()
}

/// The machine Yi runs on when it is not this one: a far host, or a phone's Mac.
pub(crate) fn elsewhere(model: &Model) -> Option<&str> {
    model.wire.host.as_deref().or(host(model))
}

/// The machine Yi runs on, by a name that is true on a phone too.
pub(crate) fn place(model: &Model) -> &str {
    elsewhere(model).unwrap_or("this Mac")
}

/// The sentence of the feed's note row.
pub fn note(table: Option<&Table>) -> Option<&str> {
    table?.find(&RowId::new(NOTE))?.words("say")
}

/// `table` without its note row: the table itself when it has none, which is every frame of a
/// feed this machine fills, so a redraw copies nothing there.
pub fn rows(table: &Table) -> Cow<'_, Table> {
    match table.find(&RowId::new(NOTE)) {
        Some(_) => Cow::Owned(table.kept(|row| (row.id.as_str() != NOTE).then(|| row.clone()))),
        None => Cow::Borrowed(table),
    }
}

/// The note as one line under a pane's header bar, keyed `<key>.note`.
pub fn line(pane: &PaneCx<'_>, key: &str, say: &str) -> El {
    let said = text(say.to_owned())
        .font(META)
        .color(colour(pane.tokens().faint));
    row().key(format!("{key}.note")).px(8.0).py(4.0).child(said)
}

#[cfg(test)]
mod tests {
    use yd_core::feed::FeedEvent;
    use yd_core::row::{Row, Rows};

    use super::*;

    #[test]
    fn the_note_is_read_and_left_out_of_the_rows() {
        let mut table = Table::default();
        let both = vec![
            Row::new("web").text("name", "web"),
            Row::new(NOTE).text("say", "cut"),
        ];
        table.apply(FeedEvent::Reset(both));
        assert_eq!(note(Some(&table)), Some("cut"));
        let listed = rows(&table);
        assert!(matches!(listed, Cow::Owned(_)));
        assert_eq!(listed.len(), 1);
        assert_eq!(note(Some(&listed)), None);
        let plain = rows(&listed);
        assert!(
            matches!(plain, Cow::Borrowed(_)),
            "a table with no note is not copied"
        );
    }
}
