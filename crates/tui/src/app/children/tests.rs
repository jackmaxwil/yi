use crate::TuiOptions;
use crate::app::App;
use yi_types::subagent::{ChildActivity, ChildId, ChildStatus, ChildUpdate};

fn update(id: &str, name: &str) -> ChildUpdate {
    ChildUpdate {
        id: ChildId(id.to_owned()),
        name: name.to_owned(),
        status: ChildStatus::Running,
        activity: ChildActivity::Waiting,
        tool_use_count: 0,
        token_count: 0,
        cost: None,
        answer_preview: None,
        error: None,
        exit: None,
        flag: None,
        session: None,
        role: None,
        task: None,
        elapsed_ms: None,
    }
}

fn fresh() -> App {
    let theme = crate::colors::Theme::new(crate::colors::ColorTier::TrueColor, true);
    let options = TuiOptions {
        model: crate::model::model_or_stub("faux", "faux-1"),
        session_name: String::new(),
        cwd: "/tmp".to_owned(),
        lane: None,
        context_window: 128_000,
        session_dir: String::new(),
        keys: Vec::new(),
        initial_prompt: None,
        pace: 0,
        follow: yi_types::config::FollowMode::default(),
        assist: None,
        start_notice: None,
    };
    App::new(options, theme, crate::keymap::default_keymap(), 80)
}

/// Invariant: a child whose card already landed in scrollback keeps its table row, so a
/// finished subagent stays there to be clicked.
#[test]
fn a_child_whose_card_landed_keeps_its_table_row() {
    let mut app = fresh();
    let mut ended = update("c1", "Finished child");
    app.adopt(&ended, None, None);
    ended.status = ChildStatus::Completed;
    app.adopt(&ended, None, None);
    app.committed_tasks.insert("c1".to_owned());
    let listed = app.roster();
    assert_eq!(listed.len(), 1, "the table lost a child whose card landed");
}
