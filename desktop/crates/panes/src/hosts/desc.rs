//! The Hosts list: columns, and what an opened host or box shows.

use yd_core::kind::Kind;
use yd_core::list::{Col, Detail, ListDesc, RowHeight, Text, Width};
use yd_core::row::Row;

const fn col(field: &'static str, title: &'static str, width: Width, text: Text) -> Col {
    Col {
        field,
        title,
        width,
        text,
    }
}

pub const DESC: ListDesc = ListDesc {
    kind: Kind::Place,
    columns: &[
        col("state", "", Width::Px(10.0), Text::Plain),
        col("name", "Name", Width::Px(150.0), Text::Name),
        col("image", "Image", Width::Fr(1.0), Text::Mono),
        col("memory", "Memory", Width::Px(60.0), Text::Plain),
        col("network", "Network", Width::Px(72.0), Text::Plain),
        col("address", "Address", Width::Px(170.0), Text::Mono),
        col("up", "Up", Width::Px(50.0), Text::Number),
    ],
    tree: true,
    height: RowHeight::Row,
    facts_per_line: 3,
    detail,
    footer: None,
};

const FACTS: [(&str, &str); 6] = [
    ("Where", "place"),
    ("CPU", "cpu"),
    ("Egress", "egress"),
    ("Address", "address"),
    ("Owner", "owner"),
    ("Image", "image"),
];

/// The facts a row has, and the reason a host is down. A first build reads files only, so an
/// opened row has no buttons: starting, stopping and removing a box stay with the session that owns it.
fn detail(row: &Row) -> Detail {
    let fact = |(label, field): &(&str, &str)| {
        let value = row.get(field)?.clone();
        (!matches!(&value, yd_core::row::Value::Text(text) if text.is_empty()))
            .then(|| ((*label).to_owned(), value))
    };
    Detail {
        facts: FACTS.iter().filter_map(fact).collect(),
        note: row.words("note").map(str::to_owned),
        ..Detail::default()
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use yd_core::row::rows_from_json;

    use super::*;

    const ROWS: &str = include_str!("../../../../fixtures/mockup/hosts.rows.json");

    fn open(id: &str) -> Result<Detail, Box<dyn Error>> {
        let rows = rows_from_json(ROWS)?;
        let row = rows
            .iter()
            .find(|row| row.id.as_str() == id)
            .ok_or("no such row")?;
        Ok(detail(row))
    }

    #[test]
    fn an_opened_box_shows_where_it_is_reached_and_who_owns_it() -> Result<(), Box<dyn Error>> {
        let labels: Vec<String> = open("box:build1:scan-01")?
            .facts
            .into_iter()
            .map(|(label, _)| label)
            .collect();
        assert!(labels.contains(&"Address".to_owned()) && labels.contains(&"Owner".to_owned()));
        Ok(())
    }

    #[test]
    fn an_unreachable_host_opens_with_the_reason_ssh_gave() -> Result<(), Box<dyn Error>> {
        let shown = open("host:lab-rack")?;
        assert_eq!(
            shown.note.as_deref(),
            Some("unreachable · connection timed out after 10 s")
        );
        Ok(())
    }
}
