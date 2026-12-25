use std::collections::HashMap;
use std::path::Path;

use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitPatch(String);

impl GitPatch {
    pub fn from_text(text: String) -> Self {
        Self(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Counts walk each hunk by its `@@` line counts, so the `--- a/` and `+++ b/` header
    /// pair is skipped by position and a body row reading `--- ` or `+++ ` is still counted.
    pub fn stats(&self) -> (u64, u64) {
        let mut added: u64 = 0;
        let mut removed: u64 = 0;
        let (mut old_left, mut new_left) = (0_u64, 0_u64);
        for line in self.0.lines() {
            if old_left == 0 && new_left == 0 {
                if let Some((old, new)) = hunk_counts(line) {
                    (old_left, new_left) = (old, new);
                }
                continue;
            }
            match line.as_bytes().first() {
                Some(b'+') => {
                    added = added.saturating_add(1);
                    new_left = new_left.saturating_sub(1);
                }
                Some(b'-') => {
                    removed = removed.saturating_add(1);
                    old_left = old_left.saturating_sub(1);
                }
                Some(b'\\') => {}
                _ => {
                    old_left = old_left.saturating_sub(1);
                    new_left = new_left.saturating_sub(1);
                }
            }
        }
        (added, removed)
    }
}

fn hunk_counts(line: &str) -> Option<(u64, u64)> {
    let ranges = line.strip_prefix("@@ -")?.split(" @@").next()?;
    let (old, new) = ranges.split_once(" +")?;
    let count = |range: &str| match range.split_once(',') {
        Some((_, count)) => count.parse().ok(),
        None => Some(1),
    };
    Some((count(old)?, count(new)?))
}

/// The `patch` / `added` / `removed` keys an edit or write result carries so the transcript
/// can render a diff body (§7). Counts cover the whole change even when the text is capped.
pub fn patch_details(patch: &GitPatch) -> Value {
    let (added, removed) = patch.stats();
    json!({
        "patch": crate::tool::detail_text(patch.as_str()),
        "added": added,
        "removed": removed,
    })
}

const CONTEXT: usize = 3;

// ponytail: the LCS table is quadratic, so a wider change region is cut at the lines that stand
// once in both texts, and one with no such line degrades to one replace-everything hunk.
const MAX_REGION_LINES: usize = 2_000;

/// Incident: a file of a million lines, almost all rewritten, took 6 seconds. All tables of one
/// script share this many cells, and a region past [`MAX_CUT_LINES`] is replaced whole.
const MAX_CELLS: usize = MAX_REGION_LINES * MAX_REGION_LINES;
const MAX_CUT_LINES: usize = 20_000;

/// Incident: 16,000 places one inside the other, each cut out of the last, overflowed the stack.
/// A region cut this many times and still too wide is replaced whole.
const MAX_CUTS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Keep,
    Remove,
    Add,
}

/// One line diff of a (before, after) pair: built once, read by every consumer of an edit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditScript {
    steps: Vec<(Op, String)>,
    after_lines: u64,
}

impl EditScript {
    /// Invariant: one LCS per pair. The table is quadratic, so a second build for the same
    /// edit is the slowest thing an edit does.
    pub fn between(pre: &str, post: &str) -> Self {
        let before = split_lines(pre);
        let after = split_lines(post);
        Self {
            steps: edit_script(&before, &after, MAX_CUTS, MAX_REGION_LINES)
                .into_iter()
                .map(|(op, line)| (op, line.to_owned()))
                .collect(),
            after_lines: u64::try_from(after.len()).unwrap_or(u64::MAX),
        }
    }

    fn borrowed(&self) -> Vec<(Op, &str)> {
        self.steps
            .iter()
            .map(|(op, line)| (*op, line.as_str()))
            .collect()
    }

    pub fn is_unchanged(&self) -> bool {
        self.steps.iter().all(|(op, _)| *op == Op::Keep)
    }

    /// Absolute paths in the headers: the permission display and ACP `diff.patch`
    /// both read them.
    pub fn patch(&self, path: &Path) -> GitPatch {
        if self.is_unchanged() {
            return GitPatch(String::new());
        }
        let hunks = hunks(&self.borrowed());
        let name = path.display();
        let mut out = format!("--- a/{name}\n+++ b/{name}\n");
        for hunk in hunks {
            out.push_str(&hunk);
        }
        GitPatch(out)
    }

    /// Line numbers in the post text that the pre text lacks, one per added or replaced line.
    /// A deletion reports the line that closed over it, so a removal-only hunk still has one.
    pub fn changed_after_lines(&self) -> Vec<u64> {
        let mut changed = Vec::new();
        let mut after_line: u64 = 1;
        for (op, _) in &self.steps {
            match op {
                Op::Keep => after_line = after_line.saturating_add(1),
                Op::Add => {
                    changed.push(after_line);
                    after_line = after_line.saturating_add(1);
                }
                Op::Remove => changed.push(after_line),
            }
        }
        changed.dedup();
        changed
    }

    /// The post lines a rendered patch shows: every changed line and its context rows.
    pub fn shown_after_lines(&self) -> Vec<u64> {
        let context = u64::try_from(CONTEXT).unwrap_or(u64::MAX);
        let mut shown: Vec<u64> = Vec::new();
        for changed in self.changed_after_lines() {
            let lo = changed.saturating_sub(context).max(1);
            let hi = changed.saturating_add(context).min(self.after_lines);
            let start = shown
                .last()
                .map_or(lo, |last| lo.max(last.saturating_add(1)));
            shown.extend(start..=hi);
        }
        shown
    }

    /// Where each line of the pre text sits in the post text, and which post lines were added.
    /// A removed or rewritten pre line maps to `None`; the vector is indexed by pre line minus one.
    pub fn line_map(&self) -> (Vec<Option<u64>>, Vec<u64>) {
        let mut map: Vec<Option<u64>> = Vec::with_capacity(self.steps.len());
        let mut authored = Vec::new();
        let mut after_line: u64 = 1;
        for (op, _) in &self.steps {
            match op {
                Op::Keep => {
                    map.push(Some(after_line));
                    after_line = after_line.saturating_add(1);
                }
                Op::Remove => map.push(None),
                Op::Add => {
                    authored.push(after_line);
                    after_line = after_line.saturating_add(1);
                }
            }
        }
        (map, authored)
    }
}

pub fn patch(pre: &str, post: &str, path: &Path) -> GitPatch {
    if pre == post {
        return GitPatch(String::new());
    }
    EditScript::between(pre, post).patch(path)
}

pub fn shown_after_lines(pre: &str, post: &str) -> Vec<u64> {
    EditScript::between(pre, post).shown_after_lines()
}

/// Where each line of `pre` sits in `post`, and which `post` lines were added. A removed or
/// rewritten `pre` line maps to `None`; the line vector is indexed by `pre` line minus one.
pub fn line_map(pre: &str, post: &str) -> (Vec<Option<u64>>, Vec<u64>) {
    EditScript::between(pre, post).line_map()
}

fn split_lines(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    lines
}

fn hunks(script: &[(Op, &str)]) -> Vec<String> {
    let mut before_no = Vec::with_capacity(script.len());
    let mut after_no = Vec::with_capacity(script.len());
    let (mut before_line, mut after_line) = (1_usize, 1_usize);
    for (op, _) in script {
        before_no.push(before_line);
        after_no.push(after_line);
        match op {
            Op::Keep => {
                before_line = before_line.saturating_add(1);
                after_line = after_line.saturating_add(1);
            }
            Op::Remove => before_line = before_line.saturating_add(1),
            Op::Add => after_line = after_line.saturating_add(1),
        }
    }
    let mut rendered = Vec::new();
    let mut index = 0;
    while index < script.len() {
        if script.get(index).map(|(op, _)| *op) == Some(Op::Keep) {
            index = index.saturating_add(1);
            continue;
        }
        let start = index.saturating_sub(CONTEXT);
        let mut end = index;
        let mut keeps = 0_usize;
        while end < script.len() {
            match script.get(end).map(|(op, _)| *op) {
                Some(Op::Keep) => {
                    keeps = keeps.saturating_add(1);
                    if keeps > CONTEXT.saturating_mul(2) {
                        break;
                    }
                }
                Some(_) => keeps = 0,
                None => break,
            }
            end = end.saturating_add(1);
        }
        let end = end.saturating_sub(keeps.saturating_sub(CONTEXT.min(keeps)));
        let Some(slice) = script.get(start..end) else {
            break;
        };
        rendered.push(render_hunk(
            slice,
            before_no.get(start).copied().unwrap_or(1),
            after_no.get(start).copied().unwrap_or(1),
        ));
        index = end;
    }
    rendered
}

fn render_hunk(slice: &[(Op, &str)], before_start: usize, after_start: usize) -> String {
    let before_count = slice
        .iter()
        .filter(|(op, _)| matches!(op, Op::Keep | Op::Remove))
        .count();
    let after_count = slice
        .iter()
        .filter(|(op, _)| matches!(op, Op::Keep | Op::Add))
        .count();
    let mut out = format!("@@ -{before_start},{before_count} +{after_start},{after_count} @@\n");
    for (op, text) in slice {
        let marker = match op {
            Op::Keep => ' ',
            Op::Remove => '-',
            Op::Add => '+',
        };
        out.push(marker);
        out.push_str(text);
        out.push('\n');
    }
    out
}

fn edit_script<'a>(
    before: &[&'a str],
    after: &[&'a str],
    cuts: usize,
    wide: usize,
) -> Vec<(Op, &'a str)> {
    let prefix = common_prefix(before, after);
    let before_tail = before.get(prefix..).unwrap_or_default();
    let after_tail = after.get(prefix..).unwrap_or_default();
    let suffix = common_suffix(before_tail, after_tail);
    let mut script: Vec<(Op, &str)> = before
        .iter()
        .take(prefix)
        .map(|line| (Op::Keep, *line))
        .collect();
    let before_mid = before_tail
        .get(..before_tail.len().saturating_sub(suffix))
        .unwrap_or_default();
    let after_mid = after_tail
        .get(..after_tail.len().saturating_sub(suffix))
        .unwrap_or_default();
    let widest = before_mid.len().max(after_mid.len());
    if widest > wide {
        // Tables this wide or less, side by side along the region, have `MAX_CELLS` together.
        let wide = wide.min(MAX_CELLS / widest);
        let cuts = if widest > MAX_CUT_LINES { 0 } else { cuts };
        script.extend(anchored_script(before_mid, after_mid, cuts, wide));
    } else {
        script.extend(lcs_script(before_mid, after_mid));
    }
    script.extend(
        before
            .iter()
            .skip(before.len().saturating_sub(suffix))
            .map(|line| (Op::Keep, *line)),
    );
    script
}

fn anchored_script<'a>(
    before: &[&'a str],
    after: &[&'a str],
    cuts: usize,
    wide: usize,
) -> Vec<(Op, &'a str)> {
    let left = cuts.checked_sub(1);
    let mut held = left.map_or_else(Vec::new, |_| anchors(before, after));
    let (false, Some(left)) = (held.is_empty(), left) else {
        let removed = before.iter().map(|line| (Op::Remove, *line));
        return removed
            .chain(after.iter().map(|line| (Op::Add, *line)))
            .collect();
    };
    held.push((before.len(), after.len()));
    let mut script = Vec::new();
    let mut from = (0_usize, 0_usize);
    for (row, column) in held {
        let above = before.get(from.0..row).unwrap_or_default();
        let below = after.get(from.1..column).unwrap_or_default();
        script.extend(edit_script(above, below, left, wide));
        script.extend(before.get(row).map(|line| (Op::Keep, *line)));
        from = (row.saturating_add(1), column.saturating_add(1));
    }
    script
}

/// Where each line stands that is there once.
fn once<'a>(lines: &[&'a str]) -> HashMap<&'a str, Option<usize>> {
    let mut at = HashMap::new();
    for (n, line) in lines.iter().enumerate() {
        at.entry(*line)
            .and_modify(|at| *at = None)
            .or_insert(Some(n));
    }
    at
}

/// The lines that stand once in both texts, the most of them that keep their order.
fn anchors(before: &[&str], after: &[&str]) -> Vec<(usize, usize)> {
    let (rows, columns) = (once(before), once(after));
    let at = |held: &HashMap<&str, Option<usize>>, line| held.get(line).copied().flatten();
    // Each pair with the one before it; `ends` has the last pair of the best run of each length.
    let mut pairs: Vec<(usize, usize, Option<usize>)> = Vec::new();
    let mut ends: Vec<usize> = Vec::new();
    for line in before {
        let (Some(row), Some(column)) = (at(&rows, line), at(&columns, line)) else {
            continue;
        };
        let length =
            ends.partition_point(|end| pairs.get(*end).is_some_and(|pair| pair.1 < column));
        let last = length.checked_sub(1).and_then(|n| ends.get(n).copied());
        match ends.get_mut(length) {
            Some(end) => *end = pairs.len(),
            None => ends.push(pairs.len()),
        }
        pairs.push((row, column, last));
    }
    let end = ends.last().and_then(|end| pairs.get(*end));
    let mut run: Vec<(usize, usize)> =
        std::iter::successors(end, |(_, _, last)| pairs.get((*last)?))
            .map(|(row, column, _)| (*row, *column))
            .collect();
    run.reverse();
    run
}

fn common_prefix(before: &[&str], after: &[&str]) -> usize {
    before
        .iter()
        .zip(after.iter())
        .take_while(|(left, right)| left == right)
        .count()
}

fn common_suffix(before: &[&str], after: &[&str]) -> usize {
    before
        .iter()
        .rev()
        .zip(after.iter().rev())
        .take_while(|(left, right)| left == right)
        .count()
}

fn lcs_script<'a>(before: &[&'a str], after: &[&'a str]) -> Vec<(Op, &'a str)> {
    let columns = after.len().saturating_add(1);
    let mut table = vec![0_u32; before.len().saturating_add(1).saturating_mul(columns)];
    let cell = |table: &[u32], row: usize, column: usize| -> u32 {
        table
            .get(row.saturating_mul(columns).saturating_add(column))
            .copied()
            .unwrap_or(0)
    };
    for row in (0..before.len()).rev() {
        for column in (0..after.len()).rev() {
            let value = if before.get(row) == after.get(column) {
                cell(&table, row.saturating_add(1), column.saturating_add(1)).saturating_add(1)
            } else {
                cell(&table, row.saturating_add(1), column).max(cell(
                    &table,
                    row,
                    column.saturating_add(1),
                ))
            };
            if let Some(slot) = table.get_mut(row.saturating_mul(columns).saturating_add(column)) {
                *slot = value;
            }
        }
    }
    let mut script = Vec::new();
    let (mut row, mut column) = (0_usize, 0_usize);
    while row < before.len() && column < after.len() {
        if before.get(row) == after.get(column) {
            script.push((Op::Keep, *before.get(row).unwrap_or(&"")));
            row = row.saturating_add(1);
            column = column.saturating_add(1);
        } else if cell(&table, row.saturating_add(1), column)
            >= cell(&table, row, column.saturating_add(1))
        {
            script.push((Op::Remove, *before.get(row).unwrap_or(&"")));
            row = row.saturating_add(1);
        } else {
            script.push((Op::Add, *after.get(column).unwrap_or(&"")));
            column = column.saturating_add(1);
        }
    }
    script.extend(before.iter().skip(row).map(|line| (Op::Remove, *line)));
    script.extend(after.iter().skip(column).map(|line| (Op::Add, *line)));
    script
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::EditScript;

    const BEFORE: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\n";
    const AFTER: &str = "one\nTWO\nthree\nfour\nsix\nseven\neight\n";

    #[test]
    fn one_script_renders_the_patch_and_each_line_view() {
        let script = EditScript::between(BEFORE, AFTER);
        let path = Path::new("/tmp/f.rs");
        assert_eq!(
            script.patch(path).as_str(),
            concat!(
                "--- a//tmp/f.rs\n",
                "+++ b//tmp/f.rs\n",
                "@@ -1,7 +1,7 @@\n",
                " one\n",
                "-two\n",
                "+TWO\n",
                " three\n",
                " four\n",
                "-five\n",
                " six\n",
                " seven\n",
                "+eight\n",
            )
        );
        assert_eq!(script.changed_after_lines(), vec![2, 5, 7]);
        assert_eq!(script.shown_after_lines(), vec![1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(
            script.line_map(),
            (
                vec![Some(1), None, Some(3), Some(4), None, Some(5), Some(6)],
                vec![2, 7],
            )
        );
    }

    #[test]
    fn an_unchanged_pair_is_no_patch_and_no_map() {
        let script = EditScript::between(BEFORE, BEFORE);
        assert!(script.is_unchanged());
        assert!(script.patch(Path::new("/tmp/f.rs")).as_str().is_empty());
        assert!(script.changed_after_lines().is_empty());
        assert_eq!(
            script.line_map(),
            (
                vec![
                    Some(1),
                    Some(2),
                    Some(3),
                    Some(4),
                    Some(5),
                    Some(6),
                    Some(7)
                ],
                Vec::new(),
            )
        );
    }

    #[test]
    fn the_changed_lines_are_post_lines_and_stay_inside_the_text() {
        let script = EditScript::between(
            "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n",
            "a\nc\nd\ne\nf\ng\nh\ni\nj\n",
        );
        assert_eq!(script.changed_after_lines(), vec![2]);
        assert!(script.shown_after_lines().iter().all(|line| *line <= 9));
        assert_eq!(script.line_map().0.len(), 10);
    }

    /// Dies with every line of a long file unmapped once it is edited at its two ends.
    #[test]
    fn a_region_too_wide_for_the_table_is_mapped_by_the_lines_that_stand_once() {
        let row = |n: usize| match n % 3 {
            0 => "}\n".to_owned(),
            _ => format!("é{n}\n"),
        };
        let was: String = (0..2_500).map(row).collect();
        let mut now = was.replace("é2498", "last").replace("é7\n", "");
        // One line moved from the end to the top holds nothing together.
        now = format!("a\nb\né2497\n{}", now.replace("é2497\n", ""));
        let (map, added) = super::line_map(&was, &now);
        let kept = |n: usize| map.get(n).copied().flatten();
        assert_eq!(
            (kept(0), kept(7), kept(1_200)),
            (Some(4), None, Some(1_203))
        );
        assert_eq!((kept(2_497), kept(2_498)), (None, None));
        assert_eq!(added, vec![1, 2, 3, 2_500]);
        let same = |end: &str| format!("{end}{}{end}", "}\n".repeat(2_000));
        let (map, added) = super::line_map(&same("a\n"), &same("b\n"));
        assert!(
            map.iter().all(Option::is_none),
            "nothing tells its lines apart"
        );
        assert_eq!(added.len(), 2_002);
    }

    /// Dies with the stack overflowed by places that stand one inside the other, each found only
    /// once the last is cut out, or with a cut left out below the limit.
    #[test]
    fn places_inside_each_other_are_cut_to_a_limit() {
        let nested = |places: usize| {
            let one = |n: usize, was: bool| match was {
                true => format!("U{}\nx{n}\nU{n}\n", n + 1),
                false => format!("y{n}\nU{}\nU{n}\n", n + 1),
            };
            let text = |was| (0..places).map(|n| one(n, was)).collect::<String>();
            let (map, _) = super::line_map(
                &format!("p\n{}e\n", text(true)),
                &format!("é\n{}f\n", text(false)),
            );
            map.iter().flatten().count()
        };
        // A cut takes a place of three lines off each end, and keeps the two lines of both.
        let fits = (667..).find(|places| {
            let table = super::MAX_CELLS / (3 * places + 2);
            3 * (places - 2 * super::MAX_CUTS) + 1 > table
        });
        let past = fits.unwrap_or_default();
        assert_eq!(nested(past - 1), 2 * (past - 1), "at the limit");
        assert_eq!(nested(past), 4 * super::MAX_CUTS, "one past it");
    }

    /// Dies with a second and more spent on a huge file that is almost all rewritten.
    #[test]
    fn a_region_past_the_limit_is_replaced_whole() {
        let kept = |lines: usize| {
            let text = |side: &str| -> String {
                let row = |n: usize| match n % 100 {
                    50 => format!("é{n}\n"),
                    _ => format!("{side}{n}\n"),
                };
                (0..lines).map(row).collect()
            };
            let (map, added) = super::line_map(&text("a"), &text("b"));
            (map.iter().flatten().count(), added.len())
        };
        let most = super::MAX_CUT_LINES;
        assert_eq!(kept(most), (most / 100, most - most / 100), "at the limit");
        assert_eq!(kept(most + 1), (0, most + 1), "one past it");
    }
}
