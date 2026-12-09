use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;

use super::Skill;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HintKind {
    Directive,
    Phrase,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub skill: String,
    pub kind: HintKind,
    pub facet: Option<String>,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub skill: Skill,
    pub score: f64,
    pub hits: Vec<Hit>,
}

#[derive(Clone)]
struct Pattern {
    skill: String,
    kind: HintKind,
    facet: Option<String>,
    text: String,
    tokens: Vec<String>,
}

struct Document {
    skill: Skill,
    fields: [BTreeMap<String, usize>; 4],
}

pub struct Matcher {
    documents: Vec<Document>,
    patterns: Vec<Pattern>,
    anchors: BTreeMap<String, Vec<(usize, usize)>>,
    document_frequency: BTreeMap<String, usize>,
    average_lengths: [f64; 4],
}

#[derive(Clone)]
struct Token {
    text: String,
    start: usize,
    end: usize,
}

fn tokens(source: &str) -> Vec<Token> {
    static EXPRESSION: std::sync::OnceLock<Option<Regex>> = std::sync::OnceLock::new();
    let Some(expression) = EXPRESSION.get_or_init(|| {
        Regex::new(r"[\p{Alphabetic}\p{Number}_]+|[^\s\p{Alphabetic}\p{Number}_]").ok()
    }) else {
        return Vec::new();
    };
    expression
        .find_iter(source)
        .map(|found| Token {
            text: found.as_str().to_lowercase(),
            start: found.start(),
            end: found.end(),
        })
        .collect()
}

fn phrases(skill: &Skill) -> Vec<Pattern> {
    let mut patterns = Vec::new();
    if let Some(triggers) = skill.frontmatter.get("trigger") {
        for text in triggers
            .split(',')
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            patterns.push(Pattern {
                skill: skill.name.clone(),
                kind: HintKind::Directive,
                facet: None,
                text: text.to_owned(),
                tokens: tokens(text).into_iter().map(|token| token.text).collect(),
            });
        }
    }
    if let Some(groups) = skill.frontmatter.get("match_phrases") {
        for row in groups.lines().map(str::trim).filter(|row| !row.is_empty()) {
            let Some((facet, alternatives)) = row.split_once(": ") else {
                continue;
            };
            for text in alternatives
                .split(" | ")
                .map(str::trim)
                .filter(|text| !text.is_empty())
            {
                patterns.push(Pattern {
                    skill: skill.name.clone(),
                    kind: HintKind::Phrase,
                    facet: Some(facet.to_owned()),
                    text: text.to_owned(),
                    tokens: tokens(text).into_iter().map(|token| token.text).collect(),
                });
            }
        }
    }
    patterns
}

fn frequencies(source: &str) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for token in tokens(source) {
        *counts.entry(token.text).or_insert(0) += 1;
    }
    counts
}

impl Matcher {
    pub fn new(skills: Vec<Skill>) -> Self {
        let patterns: Vec<Pattern> = skills.iter().flat_map(phrases).collect();
        let mut pattern_frequency = BTreeMap::new();
        for pattern in &patterns {
            for token in pattern.tokens.iter().collect::<BTreeSet<_>>() {
                *pattern_frequency.entry(token.clone()).or_insert(0_usize) += 1;
            }
        }
        let mut anchors: BTreeMap<String, Vec<(usize, usize)>> = BTreeMap::new();
        for (index, pattern) in patterns.iter().enumerate() {
            let Some((position, _)) =
                pattern
                    .tokens
                    .iter()
                    .enumerate()
                    .min_by_key(|(position, token)| {
                        (
                            pattern_frequency.get(*token).copied().unwrap_or(0),
                            std::cmp::Reverse(token.len()),
                            *position,
                        )
                    })
            else {
                continue;
            };
            anchors
                .entry(pattern.tokens[position].clone())
                .or_default()
                .push((index, position));
        }
        let documents: Vec<Document> = skills
            .into_iter()
            .map(|skill| {
                let body = std::fs::read_to_string(&skill.path)
                    .map(|source| super::body(&source).to_owned())
                    .unwrap_or_default();
                let headings = body
                    .lines()
                    .filter(|line| line.starts_with('#'))
                    .collect::<Vec<_>>()
                    .join("\n");
                let description = format!(
                    "{} {}",
                    skill.description,
                    skill
                        .frontmatter
                        .get("trigger")
                        .cloned()
                        .unwrap_or_default()
                );
                Document {
                    fields: [
                        frequencies(&skill.name.replace('-', " ")),
                        frequencies(&description),
                        frequencies(&headings),
                        frequencies(&body),
                    ],
                    skill,
                }
            })
            .collect();
        let mut document_frequency = BTreeMap::new();
        for document in &documents {
            let terms: BTreeSet<String> = document
                .fields
                .iter()
                .flat_map(|field| field.keys().cloned())
                .collect();
            for term in terms {
                *document_frequency.entry(term).or_insert(0_usize) += 1;
            }
        }
        let count = documents.len().max(1) as f64;
        let mut average_lengths = [0.0; 4];
        for (field, average) in average_lengths.iter_mut().enumerate() {
            *average = documents
                .iter()
                .map(|document| document.fields[field].values().sum::<usize>())
                .sum::<usize>() as f64
                / count;
        }
        Self {
            documents,
            patterns,
            anchors,
            document_frequency,
            average_lengths,
        }
    }

    pub fn hits(&self, query: &str) -> Vec<Hit> {
        let query_tokens = tokens(query);
        let query_text: Vec<String> = query_tokens
            .iter()
            .map(|token| token.text.clone())
            .collect();
        let mut hits = Vec::new();
        for (query_index, token) in query_tokens.iter().enumerate() {
            let Some(candidates) = self.anchors.get(&token.text) else {
                continue;
            };
            for (pattern_index, anchor) in candidates {
                let Some(pattern) = self.patterns.get(*pattern_index) else {
                    continue;
                };
                if pattern.tokens.is_empty() {
                    continue;
                }
                let Some(start) = query_index.checked_sub(*anchor) else {
                    continue;
                };
                let end = start.saturating_add(pattern.tokens.len());
                if query_text.get(start..end) != Some(pattern.tokens.as_slice()) {
                    continue;
                }
                if let (Some(first), Some(last)) =
                    (query_tokens.get(start), query_tokens.get(end - 1))
                {
                    hits.push(Hit {
                        skill: pattern.skill.clone(),
                        kind: pattern.kind,
                        facet: pattern.facet.clone(),
                        start: first.start,
                        end: last.end,
                    });
                }
            }
        }
        for pattern in &self.patterns {
            if !pattern.text.starts_with("error[") {
                continue;
            }
            for found in query.match_indices(&pattern.text) {
                hits.push(Hit {
                    skill: pattern.skill.clone(),
                    kind: pattern.kind,
                    facet: pattern.facet.clone(),
                    start: found.0,
                    end: found.0 + pattern.text.len(),
                });
            }
        }
        hits.sort_by_key(|hit| (hit.start, hit.end, hit.skill.clone()));
        hits.dedup_by(|a, b| {
            a.skill == b.skill
                && a.kind == b.kind
                && a.facet == b.facet
                && a.start == b.start
                && a.end == b.end
        });
        hits
    }

    pub fn shortlist(&self, query: &str) -> Vec<Candidate> {
        let hits = self.hits(query);
        let terms: BTreeSet<String> = tokens(query).into_iter().map(|token| token.text).collect();
        let count = self.documents.len().max(1) as f64;
        let mut candidates: Vec<Candidate> = self
            .documents
            .iter()
            .map(|document| {
                let mut score = 0.0;
                for term in &terms {
                    let df = self.document_frequency.get(term).copied().unwrap_or(0) as f64;
                    let idf = (1.0 + (count - df + 0.5) / (df + 0.5)).ln();
                    let mut frequency = 0.0;
                    for (field, weight) in [5.0, 3.0, 2.0, 0.35].into_iter().enumerate() {
                        let length = document.fields[field].values().sum::<usize>() as f64;
                        let normalization =
                            0.25 + 0.75 * length / self.average_lengths[field].max(1.0);
                        frequency += weight
                            * document.fields[field].get(term).copied().unwrap_or(0) as f64
                            / normalization;
                    }
                    score += idf * frequency / (frequency + 1.2);
                }
                Candidate {
                    hits: hits
                        .iter()
                        .filter(|hit| hit.skill == document.skill.name)
                        .cloned()
                        .collect(),
                    skill: document.skill.clone(),
                    score,
                }
            })
            .collect();
        candidates.sort_by(|a, b| {
            let a_directive = a.hits.iter().any(|hit| hit.kind == HintKind::Directive);
            let b_directive = b.hits.iter().any(|hit| hit.kind == HintKind::Directive);
            b_directive
                .cmp(&a_directive)
                .then_with(|| (!b.hits.is_empty()).cmp(&(!a.hits.is_empty())))
                .then_with(|| b.score.total_cmp(&a.score))
                .then_with(|| a.skill.name.cmp(&b.skill.name))
        });
        candidates.truncate(6);
        candidates
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Load,
    Suggest,
    Silent,
}

#[derive(Clone, Debug)]
pub struct Proposal {
    pub skill: Skill,
    pub decision: Decision,
    pub reason: String,
    pub explicit: bool,
}

fn clauses(query: &str) -> Vec<String> {
    query
        .split(['.', '!', '?', '\n'])
        .map(|clause| clause.trim().to_lowercase())
        .filter(|clause| !clause.is_empty())
        .collect()
}

fn affirmative(clause: &str) -> bool {
    ![
        "explain",
        "what does",
        "what is",
        "do not",
        "don't",
        "never",
    ]
    .iter()
    .any(|prefix| clause.starts_with(prefix))
}

fn contains_any(clause: &str, phrases: &[&str]) -> bool {
    let words: Vec<&str> = (clause.split(|character: char| !character.is_alphanumeric()))
        .filter(|word| !word.is_empty())
        .collect();
    let padded = format!(" {} ", words.join(" "));
    phrases
        .iter()
        .any(|phrase| padded.contains(&format!(" {phrase} ")))
}

impl Matcher {
    pub fn proposals(&self, query: &str) -> Vec<Proposal> {
        let mut proposals: Vec<Proposal> = explicit_names(query)
            .into_iter()
            .filter_map(|name| {
                self.documents
                    .iter()
                    .find(|document| document.skill.name == name)
                    .map(|document| Proposal {
                        skill: document.skill.clone(),
                        decision: Decision::Load,
                        reason: "explicit name".to_owned(),
                        explicit: true,
                    })
            })
            .collect();
        let clauses = clauses(query);
        let mut inferred = Vec::new();
        for candidate in self.shortlist(query) {
            let name = candidate.skill.name.as_str();
            if proposals.iter().any(|proposal| proposal.skill.name == name) {
                continue;
            }
            let directive = self.patterns.iter().any(|pattern| {
                pattern.skill == name
                    && pattern.kind == HintKind::Directive
                    && clauses.iter().any(|clause| {
                        clause.trim_start_matches("please ") == pattern.text.to_lowercase()
                    })
            });
            let profile = clauses.iter().any(|clause| {
                if !affirmative(clause) {
                    return false;
                }
                match name {
                    "debug" => {
                        contains_any(clause, &["diagnose", "debug", "figure out why", "why is"])
                            && contains_any(
                                clause,
                                &["failed", "failing", "error", "traceback", "linker"],
                            )
                    }
                    "assess" => {
                        contains_any(clause, &["analyze", "assess", "audit", "evaluate", "rate"])
                            && contains_any(
                                clause,
                                &[
                                    "repository",
                                    "repo",
                                    "codebase",
                                    "architecture",
                                    "subsystem",
                                ],
                            )
                            && !contains_any(clause, &["finished change", "acceptance criteria"])
                    }
                    "land" => contains_any(
                        clause,
                        &["commit and pr", "commit and push", "ship it", "ship this"],
                    ),
                    _ => false,
                }
            });
            if directive || profile {
                inferred.push(Proposal {
                    skill: candidate.skill,
                    decision: Decision::Load,
                    reason: if directive {
                        "exact directive"
                    } else {
                        "reviewed profile"
                    }
                    .to_owned(),
                    explicit: false,
                });
            }
        }
        if inferred.len() > 1 {
            for proposal in &mut inferred {
                proposal.decision = Decision::Suggest;
                proposal.reason = "unresolved rival".to_owned();
            }
        }
        proposals.extend(inferred);
        if !proposals
            .iter()
            .any(|proposal| proposal.decision == Decision::Load)
        {
            let named: BTreeSet<String> = proposals
                .iter()
                .map(|proposal| proposal.skill.name.clone())
                .collect();
            for candidate in self.shortlist(query).into_iter().take(2) {
                if named.contains(&candidate.skill.name) {
                    continue;
                }
                if candidate.hits.is_empty() && candidate.score <= 0.5 {
                    continue;
                }
                proposals.push(Proposal {
                    skill: candidate.skill,
                    decision: Decision::Suggest,
                    reason: "local retrieval".to_owned(),
                    explicit: false,
                });
            }
        }
        proposals
    }
}

pub fn explicit_names(query: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in query.lines() {
        let line = line.trim();
        for candidate in [line, line.strip_prefix("use ").unwrap_or("")] {
            let Some(rest) = candidate.strip_prefix('$') else {
                continue;
            };
            let name: String = rest
                .chars()
                .take_while(|character| {
                    character.is_ascii_alphanumeric() || *character == '-' || *character == '_'
                })
                .collect();
            if !name.is_empty() {
                names.push(name);
            }
        }
    }
    names.sort();
    names.dedup();
    names
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use super::{Matcher, explicit_names};
    use crate::skills::Skill;

    fn skill(name: &str, frontmatter: &[(&str, &str)], description: &str) -> Skill {
        Skill {
            name: name.to_owned(),
            description: description.to_owned(),
            path: PathBuf::from("/missing/SKILL.md"),
            frontmatter: frontmatter
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect::<BTreeMap<_, _>>(),
        }
    }

    #[test]
    fn rare_anchors_respect_token_boundaries() {
        let matcher = Matcher::new(vec![skill(
            "assess",
            &[("trigger", "audit")],
            "Audit a repository",
        )]);
        assert_eq!(matcher.hits("Fix the audio audition screen").len(), 0);
        assert_eq!(matcher.hits("Audit this repository").len(), 1);
    }

    #[test]
    fn profiles_require_an_affirmative_request_and_a_same_clause_witness() {
        let matcher = Matcher::new(vec![skill(
            "debug",
            &[],
            "Diagnose a failing build or a linker error",
        )]);
        let proposals = matcher
            .proposals("my build is failing with a weird linker error, can you figure out why");
        assert!(proposals.iter().any(|proposal| {
            proposal.skill.name == "debug" && proposal.decision == super::Decision::Load
        }));
        assert!(
            !matcher
                .proposals("Explain why the docs say not to run cargo test")
                .iter()
                .any(|proposal| proposal.decision == super::Decision::Load)
        );
    }

    #[test]
    fn publishing_loads_only_for_an_affirmative_directive() {
        let matcher = Matcher::new(vec![skill(
            "land",
            &[],
            "Commit and push work as a pull request",
        )]);
        assert!(
            matcher
                .proposals("commit and pr")
                .iter()
                .any(|proposal| proposal.decision == super::Decision::Load)
        );
        assert!(
            !matcher
                .proposals("Explain what ship it means")
                .iter()
                .any(|proposal| proposal.decision == super::Decision::Load)
        );
    }

    #[test]
    fn profile_words_do_not_match_inside_other_words() {
        let matcher = Matcher::new(vec![skill("assess", &[], "Assess repository architecture")]);
        assert!(
            !matcher
                .proposals("orchestrate the reusable primitives")
                .iter()
                .any(|proposal| proposal.decision == super::Decision::Load)
        );
        assert!(matcher.proposals("continue").is_empty());
    }

    #[test]
    fn two_supported_candidates_become_suggestions() {
        let matcher = Matcher::new(vec![
            skill("land", &[], "Commit and push work as a pull request"),
            skill("plan", &[("trigger", "commit and pr")], "Plan the work"),
        ]);
        let proposals = matcher.proposals("commit and pr");
        assert_eq!(proposals.len(), 2);
        assert!(
            proposals
                .iter()
                .all(|proposal| proposal.decision == super::Decision::Suggest)
        );
    }

    #[test]
    fn grouped_phrases_nominate_a_triggerless_skill_once_per_facet() {
        let matcher = Matcher::new(vec![skill(
            "search",
            &[(
                "match_phrases",
                "source.prior-session: previous session | last session",
            )],
            "Search earlier sessions",
        )]);
        let hits = matcher.hits("What changed in the previous session?");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].facet.as_deref(), Some("source.prior-session"));
    }

    #[test]
    fn diagnostic_prefixes_keep_their_punctuation() {
        let matcher = Matcher::new(vec![skill(
            "debug",
            &[("trigger", "error[E")],
            "Read a compiler error",
        )]);
        assert_eq!(matcher.hits("rustc error[E0277] failed").len(), 1);
    }

    #[test]
    fn body_description_recall_does_not_require_a_trigger() {
        let matcher = Matcher::new(vec![skill(
            "search",
            &[],
            "Find what a parent or earlier session decided",
        )]);
        let candidates = matcher.shortlist("What did the parent decide in the previous session?");
        assert_eq!(candidates[0].skill.name, "search");
        assert!(candidates[0].score > 0.0);
    }

    #[test]
    fn explicit_names_require_a_directive_position() {
        assert_eq!(explicit_names("use $search now"), vec!["search"]);
        assert_eq!(explicit_names("$land"), vec!["land"]);
        assert!(explicit_names("Explain what $land does").is_empty());
    }
}
