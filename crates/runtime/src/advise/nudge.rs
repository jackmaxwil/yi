//! The moments worth a second opinion that a reply can point at: a plan opening with several
//! steps, a long first list, and a check still failing after two fixes. Each is said once.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{Map, Value};

const PLAN_STEPS: u64 = 4;
const LIST_ITEMS: usize = 6;
const FIXES: u32 = 2;

#[derive(Default)]
struct Seen {
    /// An ask since the last plan or list, which the next one then rests on.
    asked: bool,
    listed: bool,
    /// A plan this session opened that has not reached [`PLAN_STEPS`] yet.
    opening: bool,
    edits: u64,
    failing: HashMap<String, Failing>,
}

struct Failing {
    at_edit: u64,
    fixes: u32,
}

/// One session's memory of which moments it has already pointed at.
#[derive(Default)]
pub(crate) struct Nudge(Mutex<Seen>);

/// How one call ended, as the reply it rides on says.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ended {
    Ok,
    Refused,
    /// A command that ran and exited non-zero.
    Red,
}

impl Nudge {
    /// The row a finished call's reply gains, if this is a moment worth asking at.
    pub(crate) fn after(
        &self,
        tool: &str,
        args: &Map<String, Value>,
        details: &Value,
        ended: Ended,
    ) -> Option<String> {
        let mut seen = self.0.lock().ok()?;
        let text = |key: &str| args.get(key).and_then(Value::as_str);
        match (tool, ended) {
            (super::NAME, Ended::Ok) => seen.asked = true,
            ("edit" | "write", Ended::Ok) => seen.edits = seen.edits.saturating_add(1),
            ("bash", Ended::Ok) => drop(seen.failing.remove(text("command")?)),
            ("bash", Ended::Red) => {
                let (command, edits) = (text("command")?, seen.edits);
                // A search that finds nothing exits non-zero too, and no edit was a fix for it.
                if !crate::ext::orchestrate::is_check(command) {
                    return None;
                }
                let failing = seen.failing.entry(command.to_owned()).or_insert(Failing {
                    at_edit: edits,
                    fixes: 0,
                });
                if failing.at_edit < edits {
                    failing.at_edit = edits;
                    failing.fixes = failing.fixes.saturating_add(1);
                    return (failing.fixes == FIXES).then(|| {
                        row("this check still fails after two fixes. Before a third, ask for a second opinion with what you tried")
                    });
                }
            }
            ("plan", Ended::Ok) => {
                // The result says which call opened the plan and how far it is; the arguments guess.
                let plan = details.get(yi_types::plan_row::KEY)?;
                let count = |key: &str| plan.get(key).and_then(Value::as_u64);
                let steps = count("total")?;
                seen.opening |= plan.get("goal").is_some();
                if count("done") == Some(0) && steps >= PLAN_STEPS && seen.opening {
                    seen.opening = false;
                    return (!std::mem::take(&mut seen.asked)).then(|| {
                        row(&format!("this plan opens with {steps} steps. If its direction could be wrong, ask for a second opinion before the first"))
                    });
                }
            }
            ("todo", Ended::Ok) if matches!(text("op"), Some("set" | "init")) => {
                let steps = steps(args);
                if !std::mem::replace(&mut seen.listed, true) && steps >= LIST_ITEMS {
                    return (!std::mem::take(&mut seen.asked)).then(|| {
                        row(&format!("this list opens with {steps} items. If its direction could be wrong, ask for a second opinion before the first"))
                    });
                }
            }
            _ => {}
        }
        None
    }
}

fn row(why: &str) -> String {
    format!("[advise: {why}: advise(question=\"…\")]")
}

/// The rows a `set` or `init` names, in whichever of its forms it came.
fn steps(args: &Map<String, Value>) -> usize {
    let len = |value: Option<&Value>| value.and_then(Value::as_array).map_or(0, Vec::len);
    let list = args.get("list").and_then(Value::as_str).unwrap_or_default();
    let listed = (list.lines())
        .filter(|line| line.trim_start().starts_with("- ["))
        .count();
    let phases = args.get("phases").and_then(Value::as_array);
    let phased: usize = (phases.into_iter().flatten())
        .map(|phase| len(phase.get("items")))
        .sum();
    [len(args.get("todos")), len(args.get("items")), phased]
        .iter()
        .fold(listed, |all, more| all.saturating_add(*more))
}

#[cfg(test)]
mod tests {
    use super::{Ended, Nudge};
    use serde_json::{Value, json};

    fn after(nudge: &Nudge, tool: &str, args: Value, ended: Ended) -> Option<String> {
        let args = args.as_object().cloned().unwrap_or_default();
        nudge.after(tool, &args, &Value::Null, ended)
    }

    fn list(rows: usize) -> String {
        let rows: Vec<String> = (0..rows).map(|n| format!("- [ ] step {n}")).collect();
        format!("## Work\n{}", rows.join("\n"))
    }

    /// Dies with a reminder on a small plan, one said twice for a plan, one for a plan reworded or
    /// carried over from before, or one that asks for the advice the plan was written on.
    #[test]
    fn a_plan_is_pointed_at_once_at_four_steps_and_never_after_an_ask() {
        let nudge = Nudge::default();
        let plan = |opens: bool, total: u64, done: u64| {
            let mut row = json!({"plan": "p", "done": done, "total": total});
            if opens {
                row["goal"] = json!("big");
            }
            let details = json!({"plan": row});
            nudge.after("plan", &serde_json::Map::new(), &details, Ended::Ok)
        };
        assert_eq!(plan(false, 9, 0), None, "opened before this process");
        assert_eq!(plan(true, 3, 0), None, "small");
        let said = plan(false, 4, 0).unwrap_or_default();
        assert!(said.contains("opens with 4 steps"), "{said}");
        assert_eq!(plan(false, 5, 0), None, "said once");
        assert_eq!(plan(true, 3, 0), None);
        assert_eq!(plan(false, 9, 2), None, "work has begun");
        after(&nudge, "advise", json!({}), Ended::Ok);
        assert_eq!(plan(true, 9, 0), None, "advised");
        assert!(plan(true, 9, 0).is_some(), "the next one");
    }

    #[test]
    fn only_the_first_list_counts_and_from_six_items() {
        let set = |rows| json!({"op": "set", "list": list(rows)});
        assert_eq!(after(&Nudge::default(), "todo", set(5), Ended::Ok), None);
        let nudge = Nudge::default();
        assert!(after(&nudge, "todo", set(6), Ended::Ok).is_some());
        assert_eq!(after(&nudge, "todo", set(9), Ended::Ok), None);
        let phases = json!({"op": "init", "phases": [{"items": ["a", "b", "c"]}, {"items": ["d", "e", "f"]}]});
        assert!(after(&Nudge::default(), "todo", phases, Ended::Ok).is_some());
    }

    /// Dies with a plain red-then-green loop nagged, a rerun counted as a fix, or a fixed check
    /// still counted against the next failure.
    #[test]
    fn a_check_is_pointed_at_when_two_fixes_did_not_turn_it_green() {
        let nudge = Nudge::default();
        let check = |ended| after(&nudge, "bash", json!({"command": "just check"}), ended);
        let edit = || after(&nudge, "edit", json!({}), Ended::Ok);
        assert_eq!(check(Ended::Red), None);
        assert_eq!(check(Ended::Red), None, "a rerun is no fix");
        edit();
        assert_eq!(check(Ended::Red), None, "one fix");
        edit();
        assert!(check(Ended::Red).is_some(), "two fixes");
        edit();
        assert_eq!(check(Ended::Red), None, "said once");
        check(Ended::Ok);
        for _ in 0..2 {
            assert_eq!(check(Ended::Red), None, "a green run starts over");
            edit();
        }
        assert!(check(Ended::Red).is_some());
        for _ in 0..4 {
            let search = json!({"command": "rg old_name src"});
            assert_eq!(after(&nudge, "bash", search, Ended::Red), None, "no check");
            edit();
        }
    }
}
