//! The entry tree `/tree` lists, against a real rewind: both branches, the leaf's lit.

use serde_json::json;

use super::{Check, head, played, recording, thread};
use crate::reduce::threads::tree::{Entries, Filter, Row, shown, start};
use crate::wire::frame::Kept;

const THREAD: &str = "01a25458-a0ab-7797-bfe8-df250b087cf7";
/// The lines before the first `session/resume`: two turns, seen only as live commits.
const LIVE: usize = 42;
/// The lines up to the replay the rewind brings.
const REWOUND: usize = 47;

/// A row as the tree draws it: its depth, whether the leaf's branch runs through it, its words.
fn drawn(rows: &[&Row]) -> Vec<(usize, bool, String)> {
    let line = |row: &&Row| {
        (
            row.depth,
            row.on_path,
            format!("{}{}", row.role.lead(), row.words),
        )
    };
    rows.iter().map(line).collect()
}

#[test]
fn a_rewound_thread_lists_both_branches_and_lights_the_leafs() -> Check {
    let (model, _) = played(&recording("session-tree.jsonl")?)?;
    let rows = thread(&model, THREAD)?.entries.rows();
    let said = shown(&rows, Filter::Said, "");
    assert_eq!(
        drawn(&said),
        [
            (0, true, "user: first question".to_owned()),
            (0, true, "assistant: faux:".to_owned()),
            (1, false, "user: second question".to_owned()),
            (1, false, "assistant: (no content)".to_owned()),
            (1, true, "user: another way".to_owned()),
            (1, true, "assistant: (no content)".to_owned()),
        ]
    );
    let lasts: Vec<bool> = said.iter().map(|row| row.last).collect();
    assert_eq!(
        lasts,
        [true, true, false, true, true, true],
        "only the first branch continues"
    );
    let opened = start(&said).map(|id| id.as_str().to_owned());
    assert_eq!(opened, said.last().map(|row| row.id.as_str().to_owned()));
    let users = shown(&rows, Filter::User, "WAY");
    assert_eq!(drawn(&users), [(1, true, "user: another way".to_owned())]);
    Ok(())
}

/// Incident: the replay after a rewind sends every entry stored, so the turn gone back past was
/// drawn again under the ones kept.
#[test]
fn a_rewound_thread_shows_only_the_messages_of_the_leafs_branch() -> Check {
    let asked = |lines: usize| -> Result<[usize; 4], Box<dyn std::error::Error>> {
        let (model, _) = played(&head("session-tree.jsonl", lines)?)?;
        let transcript = &thread(&model, THREAD)?.transcript;
        let of = |words: &str| transcript.prompted(words).count();
        let all = transcript.messages.len();
        Ok([of("first"), of("second"), of("another"), all])
    };
    assert_eq!(asked(REWOUND - 1)?, [1, 1, 0, 4]);
    assert_eq!(asked(REWOUND)?, [1, 0, 0, 2], "gone back past");
    assert_eq!(asked(usize::MAX)?, [1, 0, 1, 4], "and gone on from there");
    Ok(())
}

#[test]
fn before_the_rewind_the_tree_is_one_branch_of_live_commits() -> Check {
    let (model, _) = played(&head("session-tree.jsonl", LIVE)?)?;
    let rows = thread(&model, THREAD)?.entries.rows();
    let said = shown(&rows, Filter::Said, "");
    assert_eq!(said.len(), 4);
    assert!(said.iter().all(|row| row.depth == 0 && row.on_path));
    Ok(())
}

#[test]
fn a_parent_cycle_ends_the_leaf_walk_and_an_unheld_parent_makes_a_root() -> Check {
    let user = |id: &str, parent: &str, words: &str| {
        Kept::read(
            json!({"type": "message", "id": id, "parentId": parent, "seq": 1,
            "timestamp": 1, "message": {"role": "user", "content": words, "timestamp": 0,
            "attribution": "user"}}),
        )
    };
    let mut entries = Entries::default();
    for entry in [
        user("a", "b", "one"),
        user("b", "a", "two"),
        user("c", "gone", "three"),
    ] {
        entries.take(&entry);
    }
    entries.leaf = Some(crate::ids::EntryId::new("a"));
    let rows = entries.rows();
    assert_eq!(
        drawn(&shown(&rows, Filter::All, "")),
        [(0, false, "user: three".to_owned())]
    );
    Ok(())
}

#[test]
fn a_plan_read_holds_the_ledger_and_a_thread_with_none_holds_the_servers_refusal() -> Check {
    use crate::reduce::threads::Ledger;
    let (model, _) = played(&recording("plan-tree.jsonl")?)?;
    let planned = thread(&model, "01a25458-632f-79a4-8a33-23aefd6b85ad")?;
    let Some(Ledger::Read(read)) = &planned.ledger else {
        return Err(format!("no plan read: {:?}", planned.ledger).into());
    };
    assert_eq!(read.plan.id.to_string(), "stop-notebook-and-reader-lag");
    assert_eq!(read.plan.todos.len(), 5);
    assert!(read.subplans.is_empty());
    let bare = thread(&model, "01a25458-9ff8-7844-bf1c-64ef0b52f5ec")?;
    assert_eq!(
        bare.ledger,
        Some(Ledger::Refused(
            "no plan is open under $PROJECT/.yi/plans".to_owned()
        ))
    );
    Ok(())
}
