use yd_core::command::table::{Run, Target};

pub use yi_lsp::model::Spot;

/// Read from a `file` or `lines` address: `#L13`, `#L13:C5` or `#L13-L20`.
pub fn of(run: &Run) -> Option<Spot> {
    let Target::Thing(address) = &run.target else {
        return None;
    };
    let part = address.part_text().unwrap_or("L1");
    let first = part.split('-').next().unwrap_or(part);
    let (line, col) = first.split_once(":C").unwrap_or((first, "1"));
    let line = line.strip_prefix('L').and_then(|n| n.parse().ok());
    Some(Spot {
        path: address.id().to_owned(),
        line: line.unwrap_or(1usize).max(1),
        col: col.parse().unwrap_or(1usize).max(1),
    })
}
