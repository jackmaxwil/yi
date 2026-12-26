//! The phone's gate on rows that do nothing: every menu row, button and command box entry pressed.

#[path = "../../../../panes/tests/support/rows.rs"]
mod walk;

#[path = "../../../../panes/tests/support/does.rs"]
mod does;

#[path = "../../../../panes/tests/support/gaps.rs"]
mod gaps;

use walk::{Root, all_carried, buttons, entries, menus, promises};

use super::Check;
use crate::start::far::{self, SHARED};

/// The phone's window once a host is joined, with every panel a host can fill.
fn joined() -> super::Win {
    let win = super::init();
    if let Ok(mut hub) = win.hub.try_borrow_mut() {
        let served = far::SERVED.iter().chain(&SHARED).map(|(kind, _)| *kind);
        hub.model.wire.served = Some(served.collect());
    }
    win
}

const ROOT: Root = Root {
    init: joined,
    touch: true,
    does: |feed| {
        let shared = SHARED.iter().any(|(_, shared)| *shared == feed);
        far::source(feed).is_some() && !shared
    },
    debugger: &[
        &walk::DEBUGGER,
        // A phone's debugger panel watches the Mac's, so these reach no debugger from here.
        &[
            "debug.launch",
            "debug.attach",
            "debug.break",
            "debug.continue",
            "debug.step-over",
            "debug.step-in",
            "debug.step-out",
            "debug.restart",
            "debug.stop",
            "debug.watch",
            "debug.eval",
            "debugger.watch-variable",
        ],
    ],
};

#[test]
fn every_row_of_every_menu_does_something_on_a_phone() -> Check {
    all_carried(&ROOT, &menus(&ROOT)?)
}

#[test]
fn every_button_of_every_pane_does_something_on_a_phone() -> Check {
    all_carried(&ROOT, &buttons(&ROOT)?)
}

#[test]
fn every_entry_of_the_command_box_does_something_on_a_phone() -> Check {
    all_carried(&ROOT, &entries(&ROOT)?)
}

#[test]
fn nothing_a_pane_draws_on_a_phone_says_it_is_for_later() -> Check {
    assert_eq!(promises(&ROOT)?, Vec::<String>::new());
    Ok(())
}

const APP: does::App = does::App {
    init: super::init,
    view: super::view,
    poll: super::poll,
    ready: super::pass,
    size: super::SIZE,
    touch: true,
};

#[test]
fn a_question_keeps_what_was_typed_and_sends_nothing_on_a_phone() -> Check {
    does::a_question_keeps_what_was_typed_and_sends_nothing(&APP)
}

#[test]
fn stop_ends_what_it_names_on_a_phone() -> Check {
    does::stop_ends_what_it_names(&APP)
}

#[test]
fn stop_says_when_nothing_is_running_on_a_phone() -> Check {
    does::stop_says_when_nothing_is_running(&APP)
}

#[test]
fn the_rows_that_name_a_turn_open_it_on_a_phone() -> Check {
    does::the_rows_that_name_a_turn_open_it(&APP)
}

#[test]
fn a_full_box_says_so_in_the_rows_that_fill_it_on_a_phone() -> Check {
    does::a_full_box_says_so_in_the_rows_that_fill_it(&APP)
}

#[test]
fn the_menus_rows_fit_the_hand_on_a_phone() -> Check {
    does::the_menus_rows_fit_the_hand(&APP, 43.9, 60.0, "Put back")
}

#[test]
fn lines_are_put_back_only_after_a_question_on_a_phone() -> Check {
    does::lines_are_put_back_only_after_a_question(&APP)
}

#[test]
fn a_step_and_a_finding_open_their_agent_on_a_phone() -> Check {
    does::a_step_and_a_finding_open_their_agent(&APP)
}

#[test]
fn every_stop_of_a_child_asks_once() -> Check {
    does::every_stop_of_a_child_asks_once(&APP)
}

#[test]
fn the_change_put_back_is_the_one_pressed() -> Check {
    does::the_change_put_back_is_the_one_pressed(&APP)
}

#[test]
fn a_list_setting_is_edited_in_place_on_a_phone() -> Check {
    gaps::a_list_setting_is_edited_in_place(&APP, 43.9)
}

#[test]
fn a_counted_list_is_only_read_on_a_phone() -> Check {
    gaps::a_counted_list_is_only_read(&APP)
}

#[test]
fn plugins_and_servers_open_from_the_box_on_a_phone() -> Check {
    gaps::plugins_and_servers_open_from_the_box(&APP, 43.9)
}

#[test]
fn a_servers_prompt_is_a_command_on_a_phone() -> Check {
    gaps::a_servers_prompt_is_a_command(&APP)
}

#[test]
fn a_secret_is_shown_nowhere_on_a_phone() -> Check {
    gaps::a_secret_is_shown_nowhere(&APP, 43.9)
}

#[test]
fn usage_limits_open_as_a_card_on_a_phone() -> Check {
    gaps::usage_limits_open_as_a_card(&APP, 43.9)
}

#[test]
fn a_skill_is_picked_by_its_name_on_a_phone() -> Check {
    gaps::a_skill_is_picked_by_its_name(&APP, 43.9)
}

#[test]
fn several_questions_are_answered_in_words_on_a_phone() -> Check {
    gaps::several_questions_are_answered_in_words(&APP)
}

#[test]
fn projects_are_put_in_order_on_a_phone() -> Check {
    gaps::projects_are_put_in_order(&APP)
}

#[test]
fn a_finished_turn_chimes_for_words_sent_here_on_a_phone() -> Check {
    gaps::a_finished_turn_chimes_for_words_sent_here(&APP)
}

#[test]
fn yi_is_updated_after_one_question_on_a_phone() -> Check {
    gaps::yi_is_updated_after_one_question(&APP, 43.9)
}

#[test]
fn a_question_never_moves_to_another_change() -> Check {
    does::a_question_never_moves_to_another_change(&APP)
}

#[test]
fn a_menus_question_goes_with_its_agent() -> Check {
    does::a_menus_question_goes_with_its_agent(&APP)
}

#[test]
fn watchers_are_checked_and_stopped_on_a_phone() -> Check {
    gaps::watchers_are_checked_and_stopped(&APP, 43.9)
}
