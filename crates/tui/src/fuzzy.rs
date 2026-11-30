#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzyMatch {
    pub score: i32,
    pub indices: Vec<usize>,
}

const NEG_INF: i32 = i32::MIN / 4;

fn is_separator(ch: char) -> bool {
    matches!(ch, '/' | '-' | '_' | '.' | ' ' | ':')
}

fn boundary_bonuses(raw: &[char]) -> Vec<i32> {
    let mut bonuses = Vec::with_capacity(raw.len());
    for (index, &ch) in raw.iter().enumerate() {
        let bonus = if index == 0 {
            12
        } else if let Some(&prev) = raw.get(index.saturating_sub(1)) {
            if is_separator(prev) {
                10
            } else if ch.is_uppercase() && prev.is_lowercase() {
                8
            } else {
                0
            }
        } else {
            0
        };
        bonuses.push(bonus);
    }
    bonuses
}

fn score_token(needle: &[char], hay: &[char], bonuses: &[i32]) -> Option<(i32, Vec<usize>)> {
    let m = needle.len();
    let n = hay.len();
    if m == 0 {
        return Some((0, Vec::new()));
    }
    if m > n {
        return None;
    }

    let mut dp = vec![NEG_INF; m.saturating_mul(n)];
    let mut parent = vec![0usize; m.saturating_mul(n)];

    let first = *needle.first()?;
    for (j, &ch) in hay.iter().enumerate() {
        if ch == first {
            let bonus = bonuses.get(j).copied().unwrap_or(0);
            let pos_penalty = i32::try_from(j / 4).unwrap_or(i32::MAX / 4);
            if let Some(cell) = dp.get_mut(j) {
                *cell = 1i32.saturating_add(bonus).saturating_sub(pos_penalty);
            }
        }
    }

    for (i, &need) in needle.iter().enumerate().skip(1) {
        let prev_row = i.saturating_sub(1).saturating_mul(n);
        let cur_row = i.saturating_mul(n);
        let mut best_gap = NEG_INF;
        let mut best_gap_k = 0usize;

        for (j, &ch) in hay.iter().enumerate() {
            if j >= 2 {
                let k = j.saturating_sub(2);
                let prev_score = dp
                    .get(prev_row.saturating_add(k))
                    .copied()
                    .unwrap_or(NEG_INF);
                if prev_score > NEG_INF / 2 {
                    let cand = prev_score
                        .saturating_add(i32::try_from(k).unwrap_or(0))
                        .saturating_add(1);
                    if cand > best_gap {
                        best_gap = cand;
                        best_gap_k = k;
                    }
                }
            }
            if ch != need || j < i {
                continue;
            }
            let bonus = bonuses.get(j).copied().unwrap_or(0);
            let mut best = NEG_INF;
            let mut from = 0usize;

            let adj = j.saturating_sub(1);
            let adj_score = dp
                .get(prev_row.saturating_add(adj))
                .copied()
                .unwrap_or(NEG_INF);
            if adj_score > NEG_INF / 2 {
                let score = adj_score.saturating_add(9).saturating_add(bonus);
                if score > best {
                    best = score;
                    from = adj;
                }
            }

            if best_gap > NEG_INF / 2 {
                let j_i32 = i32::try_from(j).unwrap_or(i32::MAX / 4);
                let score = best_gap
                    .saturating_sub(j_i32)
                    .saturating_add(1)
                    .saturating_add(bonus);
                if score > best {
                    best = score;
                    from = best_gap_k;
                }
            }

            if best > NEG_INF / 2 {
                if let Some(cell) = dp.get_mut(cur_row.saturating_add(j)) {
                    *cell = best;
                }
                if let Some(cell) = parent.get_mut(cur_row.saturating_add(j)) {
                    *cell = from;
                }
            }
        }
    }

    let last_row = m.saturating_sub(1).saturating_mul(n);
    let mut best_end = None;
    let mut best_score = NEG_INF;
    for j in (m.saturating_sub(1))..n {
        let score = dp
            .get(last_row.saturating_add(j))
            .copied()
            .unwrap_or(NEG_INF);
        if score > best_score {
            best_score = score;
            best_end = Some(j);
        }
    }
    let mut cur = best_end?;
    if best_score <= NEG_INF / 2 {
        return None;
    }

    let mut indices = vec![0usize; m];
    for i in (0..m).rev() {
        if let Some(slot) = indices.get_mut(i) {
            *slot = cur;
        }
        if i > 0 {
            cur = parent
                .get(i.saturating_mul(n).saturating_add(cur))
                .copied()
                .unwrap_or(0);
        }
    }

    if m == n {
        best_score = best_score.saturating_add(20);
    }
    Some((best_score, indices))
}

pub fn match_query(query: &str, haystack: &str) -> Option<FuzzyMatch> {
    let tokens: Vec<Vec<char>> = query
        .split_whitespace()
        .map(|token| token.chars().flat_map(char::to_lowercase).collect())
        .filter(|token: &Vec<char>| !token.is_empty())
        .collect();
    if tokens.is_empty() {
        return Some(FuzzyMatch {
            score: 0,
            indices: Vec::new(),
        });
    }

    let raw: Vec<char> = haystack.chars().collect();
    let lower: Vec<char> = raw
        .iter()
        .map(|ch| ch.to_lowercase().next().unwrap_or(*ch))
        .collect();
    let bonuses = boundary_bonuses(&raw);

    let mut total = 0i32;
    let mut indices = Vec::new();
    for token in &tokens {
        let (score, matched) = score_token(token, &lower, &bonuses)?;
        total = total.saturating_add(score);
        indices.extend(matched);
    }
    indices.sort_unstable();
    indices.dedup();
    Some(FuzzyMatch {
        score: total,
        indices,
    })
}

#[cfg(test)]
mod tests {
    use super::match_query;

    #[test]
    fn empty_query_matches_with_zero_score() {
        let hit = match_query("   ", "anthropic/claude-sonnet-4");
        assert_eq!(hit.as_ref().map(|m| m.score), Some(0));
        assert!(hit.is_some_and(|m| m.indices.is_empty()));
    }

    #[test]
    fn multi_token_and_matches_out_of_order_segments() {
        let hit = match_query("sonnet ant 4", "anthropic/claude-sonnet-4");
        assert!(hit.is_some());
        assert!(match_query("sonnet openai", "anthropic/claude-sonnet-4").is_none());
    }

    #[test]
    fn boundary_and_consecutive_match_outranks_scattered_subsequence() {
        let tight = match_query("son", "anthropic/claude-sonnet-4");
        let scattered = match_query("son", "openai/o3-mini-preview-no-match-s-x-o-x-n");
        assert!(tight.is_some());
        assert!(scattered.is_some());
        assert!(
            tight.as_ref().map(|m| m.score) > scattered.as_ref().map(|m| m.score),
            "boundary consecutive hit must beat scattered chars"
        );
    }

    #[test]
    fn acronym_prefers_word_boundaries() {
        let hit = match_query("cs4", "anthropic/claude-sonnet-4");
        assert_eq!(hit.map(|m| m.indices), Some(vec![10, 17, 24]));
    }

    #[test]
    fn non_ascii_haystack_returns_char_indices_without_panicking() {
        let hit = match_query("αβ", "model/α-β-test");
        assert_eq!(hit.map(|m| m.indices), Some(vec![6, 8]));
    }
}
