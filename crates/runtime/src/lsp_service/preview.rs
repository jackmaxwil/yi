//! A change that reaches several files as the apps show it before it is made: a row for each
//! stretch of lines it touches.

use std::ops::Range;

use yi_types::search::{SEARCH_LINE, SearchHit, SearchRange};

/// What `spans`, in order and none over another, do to `text`: the ones on one line share a row.
pub(super) fn hits(text: &str, spans: &[(Range<usize>, &str)]) -> Vec<SearchHit> {
    let end_of = |at: usize| {
        let rest = text.get(at..).and_then(|rest| rest.find('\n'));
        rest.map_or(text.len(), |more| at.saturating_add(more))
    };
    let mut rows: Vec<(usize, Range<usize>, Vec<SearchRange>)> = Vec::new();
    let (mut line, mut seen) = (1_usize, 0_usize);
    for (span, put) in spans {
        let range = SearchRange {
            at: span.start,
            cut: span.len(),
            put: Some(put.replace("\r\n", "\n")),
        };
        if let Some((_, lines, ranges)) = rows.last_mut()
            && span.start <= lines.end
        {
            lines.end = lines.end.max(end_of(span.end));
            ranges.push(range);
            continue;
        }
        let head = text.get(..span.start).unwrap_or_default();
        let start = head.rfind('\n').map_or(0, |at| at.saturating_add(1));
        let past = text.get(seen..start).unwrap_or_default();
        line = line.saturating_add(past.matches('\n').count());
        seen = start;
        rows.push((line, start..end_of(span.end), vec![range]));
    }
    let shown = |(line, lines, ranges): (usize, Range<usize>, Vec<SearchRange>)| {
        let whole = text.get(lines.clone()).unwrap_or_default();
        let first = ranges.first().map_or(lines.start, |range| range.at);
        let indent = whole.len().saturating_sub(whole.trim_start().len());
        let indent = indent.min(first.saturating_sub(lines.start));
        let whole = whole.get(indent..).unwrap_or_default();
        let all = whole.chars().count();
        SearchHit {
            line,
            at: lines.start.saturating_add(indent),
            // As long as a line end, so the places in it hold.
            text: (whole.chars().take(SEARCH_LINE)).map(|c| if c == '\n' { ' ' } else { c }).collect(),
            ranges,
            cut: (all > SEARCH_LINE).then(|| {
                format!("[… {SEARCH_LINE} of {all} characters shown (SEARCH_LINE {SEARCH_LINE}); open the file for the rest]")
            }),
        }
    };
    rows.into_iter().map(shown).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies with a row that names the wrong line, two rows for one line, or a change of several
    /// lines shown as its first.
    #[test]
    fn a_change_is_a_row_for_the_lines_it_touches() {
        let text = "é\n  let 数 = 数;\nb\nc\nd";
        let at = |word: &str| text.find(word).unwrap_or_default();
        let (first, second) = (at("数"), text.rfind('数').unwrap_or_default());
        let spans = [
            (first..first + 3, "n"),
            (second..second + 3, "n"),
            (at("b")..at("d"), "x\r\n"),
        ];
        let hits = hits(text, &spans);
        let seen: Vec<_> = (hits.iter())
            .map(|hit| (hit.line, hit.at, &*hit.text, hit.ranges.len()))
            .collect();
        let want = [(2, at("let"), "let 数 = 数;", 2), (3, at("b"), "b c d", 1)];
        assert_eq!(seen, want);
        let put = hits
            .last()
            .and_then(|hit| hit.ranges.first()?.put.as_deref());
        assert_eq!(
            put,
            Some("x\n"),
            "an editor's text has one kind of line end"
        );
    }

    /// Dies with a long line cut and nothing said of it.
    #[test]
    fn a_line_past_the_limit_says_so() {
        for (long, cut) in [(SEARCH_LINE, false), (SEARCH_LINE + 1, true)] {
            let text = "é".repeat(long);
            let hits = hits(&text, &[(0..2, "e")]);
            let hit = hits.first();
            assert_eq!(hit.map(|hit| hit.text.chars().count()), Some(SEARCH_LINE));
            let said = hit.and_then(|hit| hit.cut.as_deref());
            assert_eq!(said.is_some_and(|said| said.contains("400 of 401")), cut);
        }
    }
}
