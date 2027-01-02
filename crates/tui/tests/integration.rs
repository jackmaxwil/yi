//! Every integration test of the crate in one binary, so an edit below yi-tui links one test
//! binary here, not sixteen. Cargo.toml sets `autotests = false`, so a new file here runs only
//! once it has a line below.
mod common;
#[path = "../../types/tests/support/dice.rs"]
mod dice;
#[path = "../../types/tests/support/model.rs"]
mod fixture_model;
#[path = "../../types/tests/support/repo.rs"]
mod repo;
#[path = "../../types/tests/support/scratch.rs"]
mod scratch;
#[path = "../../types/tests/support/threads.rs"]
mod threads;
#[path = "support/tool_cell.rs"]
mod tool_cell_support;
#[path = "../../types/tests/support/usage_record.rs"]
mod usage_record;

mod agents;
mod asks;
mod assist;
mod cards;
mod chain;
mod child_rows;
mod composer_box;
mod diffview;
mod highlight;
mod hud_todos;
mod input;
mod linked_paths;
mod logos;
mod markdown_render;
mod mcp;
mod model_picker;
mod motion;
mod pane_scroll;
mod pick;
mod plan_panel;
mod plan_rows;
mod plantree;
mod pycell;
mod question_card;
mod quota;
mod recap;
mod result_paint;
mod resume;
mod reveal;
mod roster;
mod run_chip;
mod secret_field;
mod settled;
mod spec_rows;
mod streaming;
mod suggest;
mod theme_list;
mod title;
#[path = "../../types/tests/support/todo_hint.rs"]
mod todo_hint;
mod toolcells;
mod tui_e2e;
mod tui_unit;
mod waits;
