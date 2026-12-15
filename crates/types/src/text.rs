//! A count's noun, pluralised.

/// `noun` with an `s` past one.
pub fn plural(count: usize, noun: &str) -> String {
    match count {
        1 => noun.to_owned(),
        _ => format!("{noun}s"),
    }
}
