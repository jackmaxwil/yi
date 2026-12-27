use std::collections::{BTreeMap, BTreeSet};

use crate::memory::rank;

/// Words a message may put between the words of a phrase, counted over the whole phrase.
const GAP: usize = 2;
const WORD: usize = 10;
const FIXED: usize = 2 * WORD;

/// `whole`: a line of the message is this phrase and nothing else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub skill: String,
    pub phrase: String,
    pub whole: bool,
}

enum Form {
    Loose(Vec<String>),
    /// Every word as written: `ship it` without its filler would fire on any "ship".
    Words(Vec<String>),
    /// Punctuation is part of it (`error[E`), so it is searched as text.
    Text(String),
}

struct Phrase {
    skill: usize,
    text: String,
    form: Form,
}

pub struct Matcher {
    skills: Vec<String>,
    phrases: Vec<Phrase>,
    by_first: BTreeMap<String, Vec<usize>>,
    vocabulary: BTreeMap<(Option<char>, usize), BTreeSet<String>>,
}

pub fn phrases(frontmatter: &BTreeMap<String, String>) -> Vec<String> {
    let field = |key: &str| frontmatter.get(key).map(String::as_str).unwrap_or_default();
    let mut all = yi_types::settings::comma_list(field("trigger"));
    let rows = field("match_phrases").lines();
    all.extend(
        rows.filter_map(|row| row.split_once(": "))
            .flat_map(|(_, row)| row.split(" | "))
            .map(|phrase| phrase.trim().to_owned())
            .filter(|phrase| !phrase.is_empty()),
    );
    all
}

fn words(text: &str) -> Vec<String> {
    text.replace('\u{2019}', "'")
        .split(|c: char| !(rank::word(c) || c == '\''))
        .map(|word| word.trim_matches('\'').to_lowercase())
        .filter(|word| !word.is_empty())
        .collect()
}

fn stems(words: &[String]) -> Vec<String> {
    words.iter().map(|word| stem(word)).collect()
}

fn content(words: &[String]) -> Vec<String> {
    let kept = (words.iter())
        .filter(|word| !rank::is_filler(word) || matches!(word.as_str(), "not" | "no" | "just"));
    kept.map(|word| stem(word)).collect()
}

/// Words another word hides in: without its ending "theme" is "them", which every request holds.
const WHOLE: [&str; 5] = ["news", "note", "plane", "rune", "theme"];

fn stem(word: &str) -> String {
    if !word.is_ascii() {
        return word.to_owned();
    }
    let endings = [
        ("ies", "y", 3),
        ("ing", "", 3),
        ("ied", "y", 3),
        ("ed", "", 3),
        ("es", "e", 3),
        ("s", "", 2),
    ];
    let cut = (endings.iter()).find_map(|(ending, back, least)| {
        let base = word.strip_suffix(ending)?;
        let cuts = base.len() >= *least && !word.ends_with("ss") && !WHOLE.contains(&word);
        cuts.then(|| format!("{base}{back}"))
    });
    let mut stem = cut.unwrap_or_else(|| word.to_owned());
    let mut tail = stem.chars().rev();
    let (last, before) = (tail.next(), tail.next());
    if stem.len() > 3 && last == before && !matches!(last, Some('s' | 'l' | 'e')) {
        stem.pop();
    }
    if stem.len() > 3 && stem.ends_with('e') && !WHOLE.contains(&stem.as_str()) {
        stem.pop();
    }
    stem
}

fn form(text: &str) -> Option<Form> {
    let plain =
        |c: char| rank::word(c) || c.is_whitespace() || matches!(c, '-' | '\'' | '\u{2019}');
    let unspaced = |c: char| ('\u{e00}'..='\u{eff}').contains(&c) || c >= '\u{2e80}';
    if !text.chars().all(plain) || text.ends_with('\'') || text.chars().any(unspaced) {
        return Some(Form::Text(text.to_lowercase()));
    }
    let raw = words(text);
    let mut meaning = content(&raw);
    meaning.dedup();
    match meaning.as_slice() {
        [] | [_] if raw.len() > 1 => Some(Form::Words(stems(&raw))),
        [] => None,
        _ => Some(Form::Loose(meaning)),
    }
}

impl Matcher {
    /// `skills` in order of preference: the earlier one wins an even match.
    pub fn new<'a>(skills: impl IntoIterator<Item = (&'a str, Vec<String>)>) -> Self {
        let mut matcher = Self {
            skills: Vec::new(),
            phrases: Vec::new(),
            by_first: BTreeMap::new(),
            vocabulary: BTreeMap::new(),
        };
        for (name, phrases) in skills {
            let skill = matcher.skills.len();
            matcher.skills.push(name.to_owned());
            for text in phrases {
                let Some(form) = form(&text) else {
                    continue;
                };
                let first = match &form {
                    Form::Loose(words) => {
                        for word in words {
                            let key = (word.chars().next(), word.chars().count());
                            let same = matcher.vocabulary.entry(key).or_default();
                            same.insert(word.clone());
                        }
                        words.first()
                    }
                    Form::Words(words) => words.first(),
                    Form::Text(_) => None,
                };
                if let Some(first) = first {
                    let at = matcher.phrases.len();
                    matcher.by_first.entry(first.clone()).or_default().push(at);
                }
                matcher.phrases.push(Phrase { skill, text, form });
            }
        }
        matcher
    }

    fn known(&self, word: &str) -> Vec<&str> {
        let (first, long) = (word.chars().next(), word.chars().count());
        let of = |long: usize| self.vocabulary.get(&(first, long));
        if let Some(known) = of(long).and_then(|same| same.get(word)) {
            return vec![known];
        }
        if long < 5 || WHOLE.contains(&word) {
            return Vec::new();
        }
        (long.saturating_sub(1)..=long.saturating_add(1))
            .filter_map(of)
            .flatten()
            .filter(|known| crate::memory::edit_distance(known, word) <= 1)
            .map(String::as_str)
            .collect()
    }

    fn starting(&self, word: &str) -> impl Iterator<Item = (usize, &Phrase)> {
        let at = self.by_first.get(word).into_iter().flatten();
        at.filter_map(|at| Some((*at, self.phrases.get(*at)?)))
    }

    pub fn hits(&self, text: &str) -> Vec<Hit> {
        let mut best: BTreeMap<usize, (usize, usize, bool)> = BTreeMap::new();
        let mut hit = |at: usize, phrase: &Phrase, score: usize, line: &str| {
            let said = line.trim().trim_end_matches(['.', '!', '?']).to_lowercase();
            let said = said.strip_prefix("please ").unwrap_or(&said);
            let whole = said == phrase.text.to_lowercase();
            let held = best.entry(phrase.skill).or_insert((score, at, whole));
            let whole = whole || held.2;
            if score > held.0 {
                *held = (score, at, whole);
            }
            held.2 = whole;
        };
        let folded = text.to_lowercase();
        for (at, phrase) in self.phrases.iter().enumerate() {
            if let Form::Text(needle) = &phrase.form
                && folded.contains(needle)
            {
                hit(at, phrase, FIXED, text);
            }
        }
        for line in text.lines() {
            let raw = words(line);
            let every = stems(&raw);
            for (start, word) in every.iter().enumerate() {
                let rest = every.get(start..).unwrap_or_default();
                for (at, phrase) in self.starting(word) {
                    if matches!(&phrase.form, Form::Words(words) if rest.starts_with(words)) {
                        hit(at, phrase, FIXED, line);
                    }
                }
            }
            let said: Vec<Vec<&str>> = content(&raw).iter().map(|word| self.known(word)).collect();
            for (start, first) in said.iter().enumerate() {
                let rest = said.get(start.saturating_add(1)..).unwrap_or_default();
                for (at, phrase) in first.iter().flat_map(|word| self.starting(word)) {
                    if let Form::Loose(words) = &phrase.form
                        && let Some(between) = in_order(words.get(1..).unwrap_or_default(), rest)
                    {
                        let score = words.len().saturating_mul(WORD).saturating_sub(between);
                        hit(at, phrase, score, line);
                    }
                }
            }
        }
        let mut ranked: Vec<(usize, (usize, usize, bool))> = best.into_iter().collect();
        ranked.sort_by_key(|(skill, (score, _, _))| (std::cmp::Reverse(*score), *skill));
        let named = ranked.into_iter().filter_map(|(skill, (_, at, whole))| {
            Some(Hit {
                skill: self.skills.get(skill)?.clone(),
                phrase: self.phrases.get(at)?.text.clone(),
                whole,
            })
        });
        named.collect()
    }
}

/// How many words stand between `words` said in order; none past [`GAP`] of them.
fn in_order(words: &[String], said: &[Vec<&str>]) -> Option<usize> {
    let window = said.iter().take(words.len().saturating_add(GAP));
    let mut left = words.iter().peekable();
    let mut between = 0_usize;
    for heard in window {
        let Some(next) = left.peek() else {
            break;
        };
        if heard.contains(&next.as_str()) {
            left.next();
        } else {
            between = between.saturating_add(1);
        }
    }
    left.peek().is_none().then_some(between)
}

/// The skills a `$name` that opens a line, or follows its opening `use`, asks for.
pub fn explicit_names(query: &str) -> BTreeSet<String> {
    let lines = query.lines().map(str::trim);
    let asked =
        lines.filter_map(|line| line.strip_prefix("use ").unwrap_or(line).strip_prefix('$'));
    asked
        .map(|rest| {
            rest.chars()
                .take_while(|c| crate::rules::name_char(*c))
                .collect::<String>()
        })
        .filter(|name| !name.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Matcher, explicit_names};

    fn said(phrase: &str, message: &str) -> bool {
        let skills = [("skill", vec![phrase.to_owned()])];
        !Matcher::new(skills).hits(message).is_empty()
    }

    /// Dies when a request in other words than the phrase's goes unnoticed: a longer sentence, a
    /// word ending, a typo, a curly apostrophe or an accent.
    #[test]
    fn a_phrase_is_heard_in_loose_wording() {
        for (phrase, message) in [
            ("create a plan", "Create a technical implementation plan"),
            ("create a plan", "can you create the plan for me"),
            ("ship in pr", "shipt it in pr"),
            ("commit and push", "committing this and pushing it"),
            ("brainstorm names", "brainstrm some names"),
            ("investigate crash", "investigaet why it crashes"),
            ("rate it", "Rate it."),
            ("doesn't start", "yi doesn\u{2019}t start"),
            (
                "r\u{e9}sum\u{e9} du plan",
                "R\u{e9}sum\u{e9} rapide du plan",
            ),
            ("pressure-test", "pressure test this idea"),
            ("make a plan", "making a plan"),
            ("paste the log", "pasted the logs"),
            ("open pr", "open prs"),
            ("change theme", "changing themes"),
            ("fix the build", "that fixes the build"),
            (
                "\u{4fee}\u{590d}\u{9519}\u{8bef}",
                "\u{8bf7}\u{4fee}\u{590d}\u{9519}\u{8bef}\u{5427}",
            ),
        ] {
            assert!(said(phrase, message), "`{phrase}` missed: {message}");
        }
    }

    /// Dies when a phrase fires on a word that merely holds it, on a third word in between, on its
    /// words in another order or on another line, or on a lone meaning word without its filler.
    #[test]
    fn a_phrase_is_not_heard_in_words_that_only_resemble_it() {
        for (phrase, message) in [
            ("rate it", "migrate it"),
            ("ship it", "the ship is late"),
            ("create a plan", "create one long technical plan"),
            ("create a plan", "the plan is to create a file"),
            ("create a plan", "create a file\nplan nothing"),
            ("ship pr", "shop pr"),
            ("review plan", "preview the plan"),
            ("run just check", "run a security check"),
            ("why not working", "why this works"),
            ("change theme", "rename these files and change them"),
            ("why not working", "why note working"),
            ("create a plan", "create a plane ticket"),
        ] {
            assert!(!said(phrase, message), "`{phrase}` fired on: {message}");
        }
    }

    /// Dies when a compiler's or a panic's own text loses its punctuation: `thread '` would then
    /// fire on every mention of a thread.
    #[test]
    fn a_phrase_with_punctuation_is_read_as_text() {
        assert!(said("error[E", "rustc says error[E0277] here"));
        assert!(said("thread '", "thread 'main' panicked"));
        assert!(!said("thread '", "the reply thread is long"));
        assert!(!said("error[E", "an error everywhere"));
    }

    #[test]
    fn the_fullest_match_comes_first_and_an_even_one_keeps_the_given_order() {
        let phrases = |all: &[&str]| all.iter().map(|text| (*text).to_owned()).collect();
        let matcher = Matcher::new([
            ("repo", phrases(&["open pr"])),
            ("bundled", phrases(&["open pr"])),
            ("long", phrases(&["open pr", "open pr for review"])),
        ]);
        let hits = matcher.hits("Open a pr for the review");
        let ranked: Vec<(&str, &str)> = (hits.iter())
            .map(|hit| (hit.skill.as_str(), hit.phrase.as_str()))
            .collect();
        assert_eq!(
            ranked,
            [
                ("long", "open pr for review"),
                ("repo", "open pr"),
                ("bundled", "open pr"),
            ]
        );
    }

    #[test]
    fn explicit_names_require_a_directive_position() {
        let names = |text| explicit_names(text).into_iter().collect::<Vec<_>>();
        assert_eq!(names("use $search now"), ["search"]);
        assert_eq!(names("$land"), ["land"]);
        assert!(names("Explain what $land does").is_empty());
    }
}
