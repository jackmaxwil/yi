//! Copy tables: every sentence the app says, checked against the record.

pub mod empty;
pub mod labels;

/// `count` with its noun: "1 host", "2 hosts".
pub fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}
