//! Desktop's gate on rows that do nothing: every menu row, button and command box entry pressed.

#[path = "../../../../../panes/tests/support/rows.rs"]
mod walk;

#[path = "../../../../../panes/tests/support/does.rs"]
mod does;

#[path = "../../../../../panes/tests/support/gaps.rs"]
mod gaps;

#[path = "../../../../../panes/tests/support/kept.rs"]
mod kept;

#[path = "../../../../../panes/tests/support/arrive.rs"]
mod arrive;

#[path = "../../../../../panes/tests/support/beside.rs"]
mod beside;

use super::Check;
use walk::{Root, all_carried, buttons, controls, entries, menus, promises};

const ROOT: Root = Root {
    init: crate::root::init,
    touch: false,
    does: |_| true,
};

#[test]
fn every_row_of_every_menu_does_something_on_a_mac() -> Check {
    all_carried(&menus(&ROOT)?)
}

#[test]
fn every_button_of_every_pane_does_something_on_a_mac() -> Check {
    all_carried(&buttons(&ROOT)?)
}

#[test]
fn every_button_over_a_file_does_something_on_a_mac() -> Check {
    all_carried(&controls(&ROOT)?)
}

#[test]
fn every_entry_of_the_command_box_does_something_on_a_mac() -> Check {
    all_carried(&entries(&ROOT)?)
}

#[test]
fn nothing_a_pane_draws_says_it_is_for_later() -> Check {
    assert_eq!(promises(&ROOT)?, Vec::<String>::new());
    Ok(())
}

const APP: does::App = does::App {
    init: crate::root::init,
    view: crate::root::view,
    poll: crate::root::poll,
    ready: |_| Ok(()),
    size: (1400.0, 900.0),
    touch: false,
    keys: crate::root::on_key,
};

#[test]
fn a_question_keeps_what_was_typed_and_sends_nothing_on_a_mac() -> Check {
    does::a_question_keeps_what_was_typed_and_sends_nothing(&APP)
}

#[test]
fn stop_ends_what_it_names_on_a_mac() -> Check {
    does::stop_ends_what_it_names(&APP)
}

#[test]
fn stop_says_when_nothing_is_running_on_a_mac() -> Check {
    does::stop_says_when_nothing_is_running(&APP)
}

#[test]
fn the_rows_that_name_a_turn_open_it_on_a_mac() -> Check {
    does::the_rows_that_name_a_turn_open_it(&APP)
}

#[test]
fn a_full_box_says_so_in_the_rows_that_fill_it_on_a_mac() -> Check {
    does::a_full_box_says_so_in_the_rows_that_fill_it(&APP)
}

#[test]
fn the_menus_rows_fit_the_hand_on_a_mac() -> Check {
    does::the_menus_rows_fit_the_hand(&APP, 0.0, 34.0, "Put these lines back as they were")
}

#[test]
fn lines_are_put_back_only_after_a_question_on_a_mac() -> Check {
    does::lines_are_put_back_only_after_a_question(&APP)
}

#[test]
fn a_step_and_a_finding_open_their_agent_on_a_mac() -> Check {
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
fn a_list_setting_is_edited_in_place_on_a_mac() -> Check {
    gaps::a_list_setting_is_edited_in_place(&APP, 0.0)
}

#[test]
fn a_counted_list_is_only_read_on_a_mac() -> Check {
    gaps::a_counted_list_is_only_read(&APP)
}

#[test]
fn plugins_and_servers_open_from_the_box_on_a_mac() -> Check {
    gaps::plugins_and_servers_open_from_the_box(&APP, 0.0)
}

#[test]
fn a_servers_prompt_is_a_command_on_a_mac() -> Check {
    gaps::a_servers_prompt_is_a_command(&APP)
}

#[test]
fn a_secret_is_shown_nowhere_on_a_mac() -> Check {
    gaps::a_secret_is_shown_nowhere(&APP, 0.0)
}

#[test]
fn a_secret_says_only_what_it_knows_on_a_mac() -> Check {
    gaps::a_secret_says_only_what_it_knows(&APP)
}

#[test]
fn a_secret_of_several_lines_is_refused_on_a_mac() -> Check {
    gaps::a_secret_of_several_lines_is_refused(&APP)
}

#[test]
fn usage_limits_open_as_a_card_on_a_mac() -> Check {
    gaps::usage_limits_open_as_a_card(&APP, 0.0)
}

#[test]
fn a_skill_is_picked_by_its_name_on_a_mac() -> Check {
    gaps::a_skill_is_picked_by_its_name(&APP, 0.0)
}

#[test]
fn several_questions_are_answered_in_words_on_a_mac() -> Check {
    gaps::several_questions_are_answered_in_words(&APP)
}

#[test]
fn projects_are_put_in_order_on_a_mac() -> Check {
    gaps::projects_are_put_in_order(&APP)
}

#[test]
fn a_finished_turn_chimes_for_words_sent_here_on_a_mac() -> Check {
    gaps::a_finished_turn_chimes_for_words_sent_here(&APP)
}

#[test]
fn yi_is_updated_after_one_question_on_a_mac() -> Check {
    gaps::yi_is_updated_after_one_question(&APP, 0.0)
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
fn watchers_are_checked_and_stopped_on_a_mac() -> Check {
    gaps::watchers_are_checked_and_stopped(&APP, 0.0)
}

/// In the smallest window, and in one shorter than its longest menu.
#[test]
fn a_menu_stays_in_its_room_on_a_mac() -> Check {
    let bare = [0.0; 4];
    does::a_menu_stays_in_its_room(&APP, &[((720.0, 480.0), bare), ((720.0, 300.0), bare)])
}

#[test]
fn a_secret_thrown_away_is_not_given_later_on_a_mac() -> Check {
    gaps::a_secret_thrown_away_is_not_given_later(&APP)
}

/// In the smallest window, in the pane and as a document of its own.
fn a_card_over_the_box(waits: &str) -> Check {
    let mut off = Vec::new();
    for (text, document) in [(1.0, false), (1.6, false), (1.0, true), (1.6, true)] {
        let room = gaps::Room {
            size: (720.0, 480.0),
            bars: (0.0, 0.0),
            text,
            document,
        };
        off.extend(gaps::pushed_off(&APP, room, waits)?);
    }
    assert_eq!(off, Vec::<String>::new());
    Ok(())
}

#[test]
fn a_card_over_the_box_leaves_it_on_screen_on_a_mac() -> Check {
    a_card_over_the_box("nothing")
}

#[test]
fn a_card_over_the_box_leaves_it_and_a_question_on_screen_on_a_mac() -> Check {
    a_card_over_the_box("a question")
}

#[test]
fn a_card_over_the_box_leaves_it_and_an_approval_on_screen_on_a_mac() -> Check {
    a_card_over_the_box("an approval")
}

/// Two windows on one hub: what is typed for one name in a window is never given for the name
/// the other asked for since.
#[test]
fn a_secret_typed_in_one_window_is_not_saved_under_the_name_another_asked_for() -> Check {
    use yd_core::grid::step::GridMsg;
    use yd_core::ids::WindowId;
    use yd_core::msg::{Msg, step};
    let chat = include_str!("../../../../../../fixtures/wire/chat-edits.jsonl");
    let (mut first, sent) = does::playing(&APP, chat, usize::MAX)?;
    let window = WindowId(7);
    let mut second = {
        let hub = std::rc::Rc::clone(&first.state.hub);
        let shown = GridMsg::Show {
            window,
            saved: "just-chat",
        };
        step(&mut hub.try_borrow_mut()?.model, Msg::Grid(shown));
        let mut win = yd_ui::win::Win::new(hub, window);
        let thread = first.state.hub.try_borrow()?;
        let thread = thread.model.wire.threads.keys().next().cloned();
        yd_ui::shown::show(&mut win, thread.ok_or("no session")?);
        let env = rune::Env::new(true, 1.0);
        let mut runtime = rune::Runtime::new(win, APP.view, APP.size, env);
        runtime.poll = Some(APP.poll);
        runtime
    };
    does::settle(&mut second);
    gaps::say(&mut first, "/secret github.token")?;
    gaps::write(&mut first, "größe-1");
    gaps::say(&mut second, "/secret db.pass")?;
    // Return before the first window drew anything of it.
    gaps::press(&mut first, rune::Key::Enter);
    let given = gaps::asked(&sent, "_yi/secret");
    assert!(
        given.is_err(),
        "github.token's value for db.pass: {given:?}"
    );
    does::settle(&mut first);
    does::settle(&mut second);
    gaps::write(&mut second, "ß-2");
    gaps::press(&mut second, rune::Key::Enter);
    let given = gaps::asked(&sent, "_yi/secret")?;
    assert_eq!(given["params"]["name"], "db.pass");
    assert_eq!(given["params"]["value"], "ß-2");
    Ok(())
}

#[test]
fn escape_closes_the_open_card_before_it_stops_a_turn_on_a_mac() -> Check {
    gaps::escape_closes_the_open_card_before_it_stops_a_turn(&APP)
}

#[test]
fn words_typed_for_a_list_stay_on_a_mac() -> Check {
    kept::words_typed_for_a_list_stay(&APP)
}

#[test]
fn a_list_changed_elsewhere_is_not_written_over_on_a_mac() -> Check {
    kept::a_list_changed_elsewhere_is_not_written_over(&APP)
}

#[test]
fn a_save_with_no_answer_says_only_what_is_known_on_a_mac() -> Check {
    kept::a_save_with_no_answer_says_only_what_is_known(&APP)
}

#[test]
fn a_table_changed_elsewhere_is_asked_about_on_a_mac() -> Check {
    kept::a_table_changed_elsewhere_is_asked_about(&APP)
}

#[test]
fn an_entry_goes_only_as_it_was_drawn_on_a_mac() -> Check {
    kept::an_entry_goes_only_as_it_was_drawn(&APP)
}

#[test]
fn what_a_page_asked_goes_with_it_on_a_mac() -> Check {
    kept::what_a_page_asked_goes_with_it(&APP)
}

#[test]
fn many_settings_are_reset_on_the_second_press_on_a_mac() -> Check {
    kept::many_settings_are_reset_on_the_second_press(&APP)
}

#[test]
fn an_earlier_question_is_opened_again_on_a_mac() -> Check {
    kept::an_earlier_question_is_opened_again(&APP)
}

#[test]
fn a_refused_table_is_put_right_and_saved_on_a_mac() -> Check {
    kept::a_refused_table_is_put_right_and_saved(&APP)
}

#[test]
fn each_refused_entry_is_given_back_on_a_mac() -> Check {
    kept::each_refused_entry_is_given_back(&APP)
}

#[test]
fn words_answer_no_question_that_is_not_shown_on_a_mac() -> Check {
    kept::words_answer_no_question_that_is_not_shown(&APP)
}

#[test]
fn an_answer_given_elsewhere_keeps_the_words_typed_here_on_a_mac() -> Check {
    kept::an_answer_given_elsewhere_keeps_the_words_typed_here(&APP)
}

#[test]
fn a_file_typed_into_and_an_open_card_keep_their_own_keys_on_a_mac() -> Check {
    kept::a_file_typed_into_and_an_open_card_keep_their_own_keys(&APP)
}

fn window(size: (f32, f32), text: f32) -> gaps::Room {
    gaps::Room {
        size,
        bars: (0.0, 0.0),
        text,
        document: false,
    }
}

#[test]
fn an_ask_comes_into_view_on_a_mac() -> Check {
    let sizes = [(720.0, 480.0), (1100.0, 700.0)];
    let rooms = sizes.map(|size| [window(size, 1.0), window(size, 1.6)]);
    arrive::an_ask_comes_into_view(&APP, &rooms.concat())
}

#[test]
fn no_key_answers_what_is_not_in_view_on_a_mac() -> Check {
    arrive::no_key_answers_what_is_not_in_view(&APP, window((720.0, 480.0), 1.0))
}

#[test]
fn a_secret_being_typed_outlasts_an_ask_on_a_mac() -> Check {
    arrive::a_secret_being_typed_outlasts_an_ask(&APP, window((720.0, 480.0), 1.0))
}

#[test]
fn an_approval_beside_a_question_is_answered_on_a_mac() -> Check {
    arrive::an_approval_beside_a_question_is_answered(&APP, window((720.0, 480.0), 1.0))
}

#[test]
fn an_emptied_table_is_known_saved_on_a_mac() -> Check {
    kept::an_emptied_table_is_known_saved(&APP)
}

#[test]
fn a_card_filled_in_leaves_an_ask_in_view_on_a_mac() -> Check {
    arrive::a_card_filled_in_leaves_an_ask_in_view(&APP, window((720.0, 480.0), 1.0))
}

#[test]
fn words_in_new_chat_outlast_the_host_on_a_mac() -> Check {
    kept::words_in_new_chat_outlast_the_host(&APP)
}

#[test]
fn words_in_a_chat_outlast_the_link_on_a_mac() -> Check {
    kept::words_in_a_chat_outlast_the_link(&APP)
}

#[test]
fn words_sent_with_the_host_away_stay_on_a_mac() -> Check {
    kept::words_sent_with_the_host_away_stay(&APP)
}

#[test]
fn a_long_ask_is_read_to_its_end_on_a_mac() -> Check {
    let pane = window((720.0, 480.0), 1.0);
    let page = gaps::Room {
        document: true,
        ..pane
    };
    // More than the room holds; a jump past what was never drawn, in the command's own scroller
    // and in the card's.
    let asks = [
        (pane, 0, 10, false),
        (page, 0, 40, true),
        (pane, 1, 24, true),
    ];
    arrive::a_long_ask_is_read_to_its_end(&APP, &asks)
}

#[test]
fn a_held_key_answers_one_ask_on_a_mac() -> Check {
    arrive::a_held_key_answers_one_ask(&APP, window((720.0, 480.0), 1.0))
}

#[test]
fn an_ask_not_drawn_is_shown_first_on_a_mac() -> Check {
    arrive::an_ask_not_drawn_is_shown_first(&APP, window((1200.0, 800.0), 1.0))
}

#[test]
fn a_suggested_prompt_answers_nothing_unseen_on_a_mac() -> Check {
    arrive::a_suggested_prompt_answers_nothing_unseen(&APP, window((720.0, 480.0), 1.0))
}

#[test]
fn words_sent_come_back_behind_another_session_on_a_mac() -> Check {
    kept::words_sent_come_back_behind_another_session(&APP)
}

#[test]
fn words_sent_by_the_button_come_back_on_a_mac() -> Check {
    kept::words_sent_by_the_button_come_back(&APP)
}

#[test]
fn an_ask_that_wraps_anew_is_read_anew_on_a_mac() -> Check {
    let rooms = [(1400.0, 900.0), (720.0, 480.0)].map(|size| window(size, 1.0));
    arrive::an_ask_that_wraps_anew_is_read_anew(&APP, rooms, (45, " und noch viel mehr dazu"))
}

#[test]
fn a_button_takes_its_own_keys_on_a_mac() -> Check {
    arrive::a_button_takes_its_own_keys(&APP, window((720.0, 480.0), 1.0))
}

#[test]
fn a_key_with_no_button_still_answers_on_a_mac() -> Check {
    arrive::a_key_with_no_button_still_answers(&APP, window((720.0, 480.0), 1.0))
}

#[test]
fn a_folder_is_read_before_a_key_allows_on_a_mac() -> Check {
    arrive::a_folder_is_read_before_a_key_allows(
        &APP,
        &[1.0, 1.6].map(|text| window((720.0, 480.0), text)),
    )
}

#[test]
fn a_key_answers_nothing_cut_on_a_mac() -> Check {
    arrive::a_key_answers_nothing_cut(&APP, &[window((720.0, 480.0), 1.0)])
}

#[test]
fn a_long_path_in_a_question_wraps_on_a_mac() -> Check {
    arrive::a_long_path_in_a_question_wraps(&APP, window((720.0, 480.0), 1.0))
}

#[test]
fn words_that_change_are_read_anew_on_a_mac() -> Check {
    arrive::words_that_change_are_read_anew(&APP, window((720.0, 480.0), 1.0))
}

#[test]
fn a_button_out_of_view_is_shown_first_on_a_mac() -> Check {
    arrive::a_button_out_of_view_is_shown_first(&APP, window((720.0, 480.0), 1.0))
}

#[test]
fn an_ask_with_no_call_shows_the_servers_words_on_a_mac() -> Check {
    arrive::an_ask_with_no_call_shows_the_servers_words(&APP, window((720.0, 480.0), 1.0))
}

#[test]
fn a_debugger_and_an_open_card_keep_their_own_keys_on_a_mac() -> Check {
    beside::a_debugger_and_an_open_card_keep_their_own_keys(&APP)
}

#[test]
fn a_secrets_words_stay_in_their_chat_on_a_mac() -> Check {
    beside::a_secrets_words_stay_in_their_chat(&APP)
}
