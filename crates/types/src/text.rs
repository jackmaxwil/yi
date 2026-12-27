//! A count's noun, pluralised.

/// `noun` with an `s` past one, or `es` after a `ch`.
pub fn plural(count: usize, noun: &str) -> String {
    match count {
        1 => noun.to_owned(),
        _ if noun.ends_with("ch") => format!("{noun}es"),
        _ => format!("{noun}s"),
    }
}
