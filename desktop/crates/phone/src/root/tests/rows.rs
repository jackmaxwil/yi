//! The phone's gate on rows that do nothing: every menu row, button and command box entry pressed.

#[path = "../../../../panes/tests/support/rows.rs"]
mod walk;

#[path = "../../../../panes/tests/support/does.rs"]
mod does;

#[path = "../../../../panes/tests/support/gaps.rs"]
mod gaps;

#[path = "../../../../panes/tests/support/kept.rs"]
mod kept;

#[path = "../../../../panes/tests/support/arrive.rs"]
mod arrive;

use rune::{Runtime, TouchPhase};
use walk::{Root, all_carried, buttons, entries, menus, promises};
use yd_core::command::by_kind::items;
use yd_core::command::table::FLIP_CHAT;
use yd_core::kind::Kind;
use yd_core::pane::PaneKind;
use yd_ui::grid_view::{picker, view};
use yd_ui::menu::command_box::{self, Found};
use yd_ui::menu::context;

use super::{Check, HELD_FRAMES, MAIN, SIZE, Win, frames, long, place};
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
    keys: super::on_key,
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
fn a_secret_says_only_what_it_knows_on_a_phone() -> Check {
    gaps::a_secret_says_only_what_it_knows(&APP)
}

#[test]
fn a_secret_of_several_lines_is_refused_on_a_phone() -> Check {
    gaps::a_secret_of_several_lines_is_refused(&APP)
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

/// Upright, and on its side, where the island and the round corners take from the left and right.
#[test]
fn a_menu_stays_in_its_room_on_a_phone() -> Check {
    let aside = ((844.0, 390.0), [0.0, 59.0, 21.0, 59.0]);
    does::a_menu_stays_in_its_room(&APP, &[(APP.size, super::INSETS), aside])
}

/// The bar's rows in the menu a finger held low in Changes opens, and what the command box
/// offers of the grid's own, the panels to show aside, in a window of `size`.
fn arranging(
    runtime: &mut Runtime<Win>,
    size: (f32, f32),
) -> Result<[Vec<&'static str>; 2], Box<dyn std::error::Error>> {
    frames(runtime, size);
    runtime.update(|win, tx| yd_panes::compact::show(win, tx, PaneKind::Changes));
    frames(runtime, size);
    let changes = |key: &String| key.starts_with("changes-") && key.ends_with(".rows");
    let rows = runtime
        .elements()
        .iter()
        .find_map(|e| e.key.clone().filter(changes));
    let [x, y, w, h] = place(runtime, &rows.ok_or("no changes")?)?;
    let (x, y) = (x + w / 2.0, y + h - 30.0);
    runtime.touch(1, TouchPhase::Started, x, y, 0.0);
    for _ in 0..HELD_FRAMES {
        runtime.frame(1.0 / 60.0);
    }
    runtime.touch(1, TouchPhase::Ended, x, y, 0.8);
    frames(runtime, size);
    place(runtime, &format!("{}.row.thing.ask", context::KEY))?;
    let bar = items(Kind::Pane).iter().map(|item| item.command.0);
    let bar = bar.filter(|id| place(runtime, &format!("{}.row.{id}", context::KEY)).is_ok());
    let hub = runtime.state.hub.try_borrow()?;
    let found = command_box::search(&hub, MAIN, "");
    let listed = |id| {
        let is = |found: &Found| matches!(found, Found::Command(each, ..) if *each == id);
        found.iter().any(is)
    };
    let grid = view::commands().filter(|each| picker::pane_of(each.id).is_none());
    let grid = grid.map(|each| each.id).chain([FLIP_CHAT]);
    let grid = grid.filter(|id| listed(*id)).map(|id| id.0);
    Ok([bar.collect(), grid.collect()])
}

/// Dies with a row or a command on a phone that only changes a grid it does not draw: Split
/// right showed nothing (#3223). A command new to the grid has to be decided on here.
#[test]
fn a_phone_offers_nothing_that_only_arranges_a_grid() -> Check {
    let mut runtime = long()?;
    let [bar, grid] = arranging(&mut runtime, SIZE)?;
    assert_eq!(bar, Vec::<&str>::new());
    let shows = ["tab.close", "tab.previous", "tab.next", "pane.close"];
    assert_eq!(grid, shows);
    context::close(&mut runtime.state);
    let [bar, grid] = arranging(&mut runtime, (1194.0, 834.0))?;
    let bars = [
        "pane.to-side",
        "pane.to-shelf",
        "tab.split-right",
        "tab.split-down",
        "tab.keep",
        "tab.keep-across",
        "pane.always-here",
    ];
    assert_eq!(bar, bars, "an iPad draws the grid");
    for id in [
        "pane.split",
        "pane.keep-across",
        "layout.review",
        "layout.flip-chat",
    ] {
        assert!(grid.contains(&id), "{id}: {grid:?}");
    }
    Ok(())
}

#[test]
fn a_secret_thrown_away_is_not_given_later_on_a_phone() -> Check {
    gaps::a_secret_thrown_away_is_not_given_later(&APP)
}

#[test]
fn a_card_over_the_box_leaves_it_and_a_question_on_screen_on_a_phone() -> Check {
    let mut off = Vec::new();
    for (size, bars) in [
        ((390.0, 844.0), (59.0, 336.0)),
        ((375.0, 667.0), (20.0, 260.0)),
    ] {
        for text in [1.0, 1.6] {
            for waits in ["nothing", "a question", "an approval"] {
                let document = false;
                let room = gaps::Room {
                    size,
                    bars,
                    text,
                    document,
                };
                off.extend(gaps::pushed_off(&APP, room, waits)?);
            }
        }
    }
    assert_eq!(off, Vec::<String>::new());
    Ok(())
}

#[test]
fn escape_closes_the_open_card_before_it_stops_a_turn_on_a_phone() -> Check {
    gaps::escape_closes_the_open_card_before_it_stops_a_turn(&APP)
}

#[test]
fn words_typed_for_a_list_stay_on_a_phone() -> Check {
    kept::words_typed_for_a_list_stay(&APP)
}

#[test]
fn a_list_changed_elsewhere_is_not_written_over_on_a_phone() -> Check {
    kept::a_list_changed_elsewhere_is_not_written_over(&APP)
}

#[test]
fn a_save_with_no_answer_says_only_what_is_known_on_a_phone() -> Check {
    kept::a_save_with_no_answer_says_only_what_is_known(&APP)
}

#[test]
fn a_table_changed_elsewhere_is_asked_about_on_a_phone() -> Check {
    kept::a_table_changed_elsewhere_is_asked_about(&APP)
}

#[test]
fn an_entry_goes_only_as_it_was_drawn_on_a_phone() -> Check {
    kept::an_entry_goes_only_as_it_was_drawn(&APP)
}

#[test]
fn what_a_page_asked_goes_with_it_on_a_phone() -> Check {
    kept::what_a_page_asked_goes_with_it(&APP)
}

#[test]
fn many_settings_are_reset_on_the_second_press_on_a_phone() -> Check {
    kept::many_settings_are_reset_on_the_second_press(&APP)
}

#[test]
fn an_earlier_question_is_opened_again_on_a_phone() -> Check {
    kept::an_earlier_question_is_opened_again(&APP)
}

#[test]
fn a_refused_table_is_put_right_and_saved_on_a_phone() -> Check {
    kept::a_refused_table_is_put_right_and_saved(&APP)
}

#[test]
fn each_refused_entry_is_given_back_on_a_phone() -> Check {
    kept::each_refused_entry_is_given_back(&APP)
}

#[test]
fn words_answer_no_question_that_is_not_shown_on_a_phone() -> Check {
    kept::words_answer_no_question_that_is_not_shown(&APP)
}

#[test]
fn an_answer_given_elsewhere_keeps_the_words_typed_here_on_a_phone() -> Check {
    kept::an_answer_given_elsewhere_keeps_the_words_typed_here(&APP)
}

/// A phone's search finds the pages the Mac has as tabs, by what is done on them too.
#[test]
fn a_search_finds_the_pages() -> Check {
    let (mut runtime, _) = does::playing(&APP, gaps::LISTS, gaps::SETTINGS)?;
    gaps::settings(&APP, &mut runtime, "Release")?;
    assert!(!does::says(&runtime, "No setting matches"));
    does::tap(&mut runtime, ".way.6")?;
    does::ending(&runtime, ".update.go")?;
    Ok(())
}

/// Settings beside a chat on an iPad: every page's own buttons and a list's field lie inside the
/// pane, wide enough to use, and there is a way back.
fn settings_beside_a_chat(app: &does::App) -> Check {
    let (mut runtime, sent) = kept::open(app, "routing.order", &serde_json::json!(["Größe AG"]))?;
    let edge = app.size.0;
    let inside = |runtime: &Runtime<Win>, end: &str, least: f32| -> Check {
        let [x, y, wide, high] = does::ending(runtime, end)?.rect;
        let zoom = runtime.zoom();
        assert!(
            wide * zoom >= least
                && x >= 0.0
                && (x + wide) * zoom <= edge + 0.5
                && (y + high) * zoom <= app.size.1 + 0.5,
            "{end} at {x} {y}, {wide} by {high}, in {edge}"
        );
        Ok(())
    };
    does::ending(&runtime, ".composer.input").map_err(|_| "no chat beside it")?;
    inside(&runtime, ".control.routing.order.add", 120.0)?;
    inside(&runtime, ".control.routing.order.go", 30.0)?;
    inside(&runtime, ".control.routing.order.done", 30.0)?;
    let back = format!("settings-{}.back", kept::pane(&runtime)?.0);
    gaps::write(&mut runtime, "x");
    gaps::press(&mut runtime, rune::Key::Escape);
    does::tap(&mut runtime, ".search.input")?;
    gaps::press(&mut runtime, rune::Key::Escape);
    for (way, button) in [("6", ".update.go"), ("4", ".docs.Login")] {
        if does::ending(&runtime, &back).is_ok() {
            does::tap(&mut runtime, &back)?;
        }
        let way_in = does::ending(&runtime, &format!(".way.{way}"))?.key;
        let way_in = way_in.ok_or("no key")?;
        let to = way_in.clone();
        runtime.update(move |_, tx| tx.scroll_key_to(to, 60.0));
        does::settle(&mut runtime);
        does::tap(&mut runtime, &way_in)?;
        if way == "4" {
            let read = gaps::asked(&sent, "_yi/ext_list")?;
            let row = serde_json::json!({"kind": "mcp", "id": "docs", "state": "unauthorized",
                "applies": "live", "actions": ["login", "probe", "disable", "restart", "remove"],
                "summary": "Größe und Maß", "source": "file"});
            gaps::answer(
                &mut runtime,
                &read,
                "result",
                &serde_json::json!({ "rows": [row] }),
            )?;
        }
        inside(&runtime, button, 40.0)?;
        inside(&runtime, &back, 44.0)?;
    }
    Ok(())
}

#[test]
fn settings_beside_a_chat_can_be_used_on_an_ipad() -> Check {
    for size in [(1024.0, 768.0), (1366.0, 1024.0)] {
        settings_beside_a_chat(&does::App { size, ..APP })?;
    }
    Ok(())
}

#[test]
fn a_file_typed_into_and_an_open_card_keep_their_own_keys_on_a_phone() -> Check {
    kept::a_file_typed_into_and_an_open_card_keep_their_own_keys(&APP)
}

/// The two phones, their keyboards up.
fn phones(text: f32) -> [gaps::Room; 2] {
    let room = |size, bars| gaps::Room {
        size,
        bars,
        text,
        document: false,
    };
    [
        room((375.0, 667.0), (20.0, 260.0)),
        room((390.0, 844.0), (59.0, 336.0)),
    ]
}

#[test]
fn an_ask_comes_into_view_on_a_phone() -> Check {
    arrive::an_ask_comes_into_view(&APP, &[phones(1.0), phones(1.6)].concat())
}

#[test]
fn no_key_answers_what_is_not_in_view_on_a_phone() -> Check {
    arrive::no_key_answers_what_is_not_in_view(&APP, phones(1.0)[0])
}

#[test]
fn a_secret_being_typed_outlasts_an_ask_on_a_phone() -> Check {
    arrive::a_secret_being_typed_outlasts_an_ask(&APP, phones(1.0)[0])
}

/// Drags a finger up by `by` from `x`, `y`, and holds it before it lifts, so that nothing glides.
fn drags(
    runtime: &mut rune::Runtime<yd_ui::win::Win>,
    (x, y, by): (f32, f32, f32),
    time: &mut f64,
) {
    use rune::TouchPhase::{Ended, Moved, Started};
    runtime.touch(1, Started, x, y, *time);
    for step in 1..=10_u8 {
        *time += 0.016;
        runtime.touch(1, Moved, x, y - by * f32::from(step) / 10.0, *time);
        runtime.frame(1.0 / 60.0);
    }
    *time += 0.5;
    runtime.touch(1, Ended, x, y - by, *time);
    runtime.frame(1.0 / 60.0);
    *time += 0.5;
}

/// Dies with an open list that takes every drag, so that an ask under it is never reached.
#[test]
fn a_drag_goes_past_an_open_list_to_the_ask_under_it() -> Check {
    for room in [phones(1.0), phones(1.6)].concat() {
        let (mut runtime, _) = arrive::open(&APP, room, 0, "/")?;
        arrive::comes(&mut runtime, 0)?;
        arrive::away(&mut runtime, "/")?;
        assert!(arrive::off(&runtime, room, 0)? > 1.0, "all of it fits");
        let [x, y, w, _] = does::ending(&runtime, ".composer.commands.new")?.visible;
        let (x, y) = (x + w / 2.0, y + 60.0);
        let mut time = 10.0;
        for _ in 0..80 {
            drags(&mut runtime, (x, y, 100.0), &mut time);
        }
        let past = arrive::off(&runtime, room, 0)?;
        assert!(past <= 1.0, "it stays under the list by {past} in {room:?}");
    }
    Ok(())
}

#[test]
fn an_approval_beside_a_question_is_answered_on_a_phone() -> Check {
    arrive::an_approval_beside_a_question_is_answered(&APP, phones(1.0)[0])
}

#[test]
fn an_emptied_table_is_known_saved_on_a_phone() -> Check {
    kept::an_emptied_table_is_known_saved(&APP)
}

#[test]
fn a_card_filled_in_leaves_an_ask_in_view_on_a_phone() -> Check {
    arrive::a_card_filled_in_leaves_an_ask_in_view(&APP, phones(1.0)[0])
}

#[test]
fn words_in_new_chat_outlast_the_host_on_a_phone() -> Check {
    kept::words_in_new_chat_outlast_the_host(&APP)
}

#[test]
fn words_in_a_chat_outlast_the_link_on_a_phone() -> Check {
    kept::words_in_a_chat_outlast_the_link(&APP)
}

#[test]
fn words_sent_with_the_host_away_stay_on_a_phone() -> Check {
    kept::words_sent_with_the_host_away_stay(&APP)
}

#[test]
fn a_long_ask_is_read_to_its_end_on_a_phone() -> Check {
    let [small, tall] = phones(1.6);
    // More than the room holds; a question whose first answer is enough; a jump past a line.
    let asks = [
        (small, 0, 10, false),
        (small, 1, 3, false),
        (tall, 0, 10, true),
    ];
    arrive::a_long_ask_is_read_to_its_end(&APP, &asks)
}

#[test]
fn a_held_key_answers_one_ask_on_a_phone() -> Check {
    arrive::a_held_key_answers_one_ask(&APP, phones(1.0)[0])
}

#[test]
fn an_ask_not_drawn_is_shown_first_on_a_phone() -> Check {
    arrive::an_ask_not_drawn_is_shown_first(&APP, phones(1.0)[0])
}

#[test]
fn a_suggested_prompt_answers_nothing_unseen_on_a_phone() -> Check {
    arrive::a_suggested_prompt_answers_nothing_unseen(&APP, phones(1.0)[0])
}

#[test]
fn words_sent_come_back_behind_another_session_on_a_phone() -> Check {
    kept::words_sent_come_back_behind_another_session(&APP)
}

#[test]
fn words_sent_by_the_button_come_back_on_a_phone() -> Check {
    kept::words_sent_by_the_button_come_back(&APP)
}

#[test]
fn an_ask_that_wraps_anew_is_read_anew_on_a_phone() -> Check {
    // With no keyboard up, then with one and the largest text.
    let narrow = phones(1.6)[1];
    let wide = gaps::Room {
        bars: (59.0, 34.0),
        text: 1.0,
        ..narrow
    };
    let words = (45, " und noch viel mehr dazu");
    arrive::an_ask_that_wraps_anew_is_read_anew(&APP, [wide, narrow], words)
}

#[test]
fn a_button_takes_its_own_keys_on_a_phone() -> Check {
    arrive::a_button_takes_its_own_keys(&APP, phones(1.0)[0])
}

/// Dies with a finger on the words of an ask that never brings its buttons on screen.
#[test]
fn a_drag_on_an_ask_reaches_its_buttons() -> Check {
    let rooms = [phones(1.0), phones(1.6)].concat();
    let words = (1..=20).map(|n| format!("echo Größe {n}"));
    let words = words.collect::<Vec<_>>().join("\\n");
    let buttons: [&[&str]; 2] = [
        &[".approval.allow", ".approval.always", ".approval.deny"],
        &[".question.option.1", ".question.option.2", ".question.skip"],
    ];
    for (room, nth) in rooms.iter().flat_map(|room| [(room, 0), (room, 1)]) {
        let (mut runtime, _) = arrive::asking(
            &APP,
            *room,
            nth,
            [[arrive::COMMAND, arrive::QUESTION][nth], &words],
        )?;
        let [x, y, w, h] = does::ending(&runtime, [".command", ".question.prompt"][nth])?.visible;
        let (at, mut time) = ((x + w / 2.0, y + h - 4.0, 30.0), 10.0);
        let mut left = buttons[nth].to_vec();
        for _ in 0..120 {
            let mut still = Vec::new();
            for button in left {
                let key = does::ending(&runtime, button)?.key.ok_or("no key")?;
                if gaps::hidden(&runtime, *room, &key)? > 1.0 {
                    still.push(button);
                }
            }
            left = still;
            drags(&mut runtime, at, &mut time);
        }
        assert_eq!(left, Vec::<&str>::new(), "ask {nth} in {room:?}");
    }
    Ok(())
}

#[test]
fn a_key_with_no_button_still_answers_on_a_phone() -> Check {
    arrive::a_key_with_no_button_still_answers(&APP, phones(1.0)[0])
}

#[test]
fn a_folder_is_read_before_a_key_allows_on_a_phone() -> Check {
    arrive::a_folder_is_read_before_a_key_allows(&APP, &[phones(1.0), phones(1.6)].concat())
}

#[test]
fn a_key_answers_nothing_cut_on_a_phone() -> Check {
    arrive::a_key_answers_nothing_cut(&APP, &[phones(1.0)[0]])
}

#[test]
fn a_long_path_in_a_question_wraps_on_a_phone() -> Check {
    arrive::a_long_path_in_a_question_wraps(&APP, phones(1.0)[0])
}

#[test]
fn words_that_change_are_read_anew_on_a_phone() -> Check {
    arrive::words_that_change_are_read_anew(&APP, phones(1.0)[0])
}

#[test]
fn a_button_out_of_view_is_shown_first_on_a_phone() -> Check {
    arrive::a_button_out_of_view_is_shown_first(&APP, phones(1.0)[0])
}

#[test]
fn an_ask_with_no_call_shows_the_servers_words_on_a_phone() -> Check {
    arrive::an_ask_with_no_call_shows_the_servers_words(&APP, phones(1.0)[0])
}
