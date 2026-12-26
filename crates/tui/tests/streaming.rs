//! The streaming commit path against its one invariant: what a message commits to scrollback,
//! slice by slice, is what the history rebuilds on a resize.

use crate::common;
use crate::common::flat_trimmed as flat;

use serde_json::json;
use yi_tui::app::{App, TuiOptions};
use yi_tui::cell::TranscriptMode;
use yi_tui::colors::{ColorTier, Theme};
use yi_tui::keymap::default_keymap;
use yi_types::event::{AgentEvent, AssistantMessageEvent};
use yi_types::message::{AgentMessage, Content, StopReason, Usage};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn app(rows: usize) -> App {
    let mut app = App::new(
        TuiOptions {
            session_name: "streaming".to_owned(),
            ..common::options()
        },
        Theme::new(ColorTier::TrueColor, true),
        default_keymap(),
        80,
    );
    app.set_rows(rows);
    app
}

fn text(text: &str) -> Content {
    Content::Text {
        text: text.to_owned(),
        text_signature: None,
    }
}

fn thinking(text: &str) -> Content {
    Content::Thinking {
        thinking: text.to_owned(),
        thinking_signature: None,
        redacted: None,
        reasoning_field: None,
        reasoning_details: None,
    }
}

fn assistant(content: Vec<Content>, stop_reason: StopReason) -> AgentMessage {
    AgentMessage::Assistant {
        content,
        api: "faux".to_owned(),
        provider: "faux".to_owned(),
        model: "faux-1".to_owned(),
        response_model: None,
        response_id: None,
        diagnostics: None,
        usage: Usage::zero(),
        stop_reason,
        deferred: None,
        error_message: None,
        raw_stop_reason: None,
        end_turn: None,
        timestamp: 0,
    }
}

/// Grows `blocks` a character at a time, the way deltas arrive, then ends the message with
/// `last`; returns every row committed to scrollback.
fn stream_blocks(app: &mut App, blocks: &[Content], last: Vec<Content>) -> Vec<String> {
    let mut scroll = Vec::new();
    app.reduce_agent(AgentEvent::MessageStart {
        message: assistant(Vec::new(), StopReason::Stop),
    });
    let mut grown: Vec<Content> = Vec::new();
    for block in blocks {
        let (whole, make): (&str, fn(&str) -> Content) = match block {
            Content::Text { text: t, .. } => (t, text),
            Content::Thinking { thinking: t, .. } => (t, thinking),
            _ => continue,
        };
        grown.push(make(""));
        for (at, ch) in whole.char_indices() {
            if let Some(slot) = grown.last_mut() {
                *slot = make(&whole[..at + ch.len_utf8()]);
            }
            app.reduce_agent(AgentEvent::MessageUpdate {
                assistant_message_event: AssistantMessageEvent::Start {
                    partial: assistant(grown.clone(), StopReason::Stop),
                },
            });
            scroll.extend(flat(&app.take_commits()));
        }
    }
    app.reduce_agent(AgentEvent::MessageEnd {
        message: assistant(last, StopReason::Stop),
    });
    scroll.extend(flat(&app.take_commits()));
    scroll
}

fn stream(app: &mut App, source: &str) -> Vec<String> {
    stream_blocks(app, &[text(source)], vec![text(source)])
}

/// Rows as the reader sees them: trailing blank rows are the next cell's to own.
fn trimmed(mut rows: Vec<String>) -> Vec<String> {
    while rows.last().is_some_and(String::is_empty) {
        rows.pop();
    }
    rows
}

/// Scrollback as committed, and the history's rebuild of it.
fn both(app: &App, scroll: Vec<String>) -> (Vec<String>, Vec<String>) {
    (trimmed(scroll), trimmed(flat(&app.reflowed(2_000))))
}

#[track_caller]
fn agree(app: &App, scroll: Vec<String>) -> Vec<String> {
    let (scroll, reflow) = both(app, scroll);
    let at = scroll
        .iter()
        .zip(&reflow)
        .position(|(a, b)| a != b)
        .unwrap_or(scroll.len().min(reflow.len()));
    let window = |rows: &[String]| {
        rows.get(at.saturating_sub(2)..(at + 3).min(rows.len()))
            .map(<[String]>::to_vec)
    };
    assert!(
        scroll == reflow,
        "scrollback and its rebuild disagree at row {at}:\n scroll {:?}\n reflow {:?}",
        window(&scroll),
        window(&reflow)
    );
    scroll
}

#[test]
fn text_after_a_fence_rebuilds_as_prose() {
    let mut app = app(40);
    let scroll = stream(
        &mut app,
        "Look:\n\n```rust\nfn a() {}\nfn b() {}\n```\n\nAfter the fence.\n",
    );
    let rows = agree(&app, scroll);
    assert_eq!(rows.last().map(String::as_str), Some("  After the fence."));
}

#[test]
fn a_forced_cut_keeps_bullets_and_nesting() {
    let mut app = app(12);
    let source: String = std::iter::once("Plan:\n\n".to_owned())
        .chain(
            (0..4).map(|i| format!("- top {i}\n  - child a{i}\n  - child b{i}\n  - child c{i}\n")),
        )
        .collect();
    let scroll = stream(&mut app, &source);
    let rows = agree(&app, scroll);
    assert!(
        rows.iter().any(|row| row.contains("◦ child a0")),
        "{rows:?}"
    );
}

#[test]
fn a_forced_cut_never_splits_bold_or_renumbers_a_list() {
    let mut app = app(12);
    let bold = format!(
        "{} **this bold phrase spans several words and should stay bold across rows** {}\n",
        "word ".repeat(60),
        "tail ".repeat(40)
    );
    let scroll = stream(&mut app, &bold);
    let rows = agree(&app, scroll);
    assert!(!rows.iter().any(|row| row.contains("**")), "{rows:?}");

    let mut app = self::app(12);
    let list: String = std::iter::once("Steps:\n\n".to_owned())
        .chain((0..10).map(|i| format!("1. step {i}\n")))
        .collect();
    let scroll = stream(&mut app, &list);
    let rows = agree(&app, scroll);
    assert!(
        rows.iter().any(|row| row.contains("10. step 9")),
        "{rows:?}"
    );
}

#[test]
fn an_inline_triple_backtick_is_not_a_fence() {
    let mut app = app(40);
    let scroll = stream(
        &mut app,
        "```rust``` marks the block language.\n\nNext paragraph here.\n\nLast one.\n",
    );
    let rows = agree(&app, scroll);
    let count = rows
        .iter()
        .filter(|row| row.contains("marks the block"))
        .count();
    assert_eq!(count, 1, "{rows:?}");
}

#[test]
fn a_blank_line_inside_a_list_item_is_not_a_cut() {
    let mut app = app(40);
    let scroll = stream(
        &mut app,
        "1. Install the tool.\n\n   Run it once to create the config.\n\n   - check the path\n   - check the key\n\n2. Start the server.\n",
    );
    let rows = agree(&app, scroll);
    assert!(
        rows.iter().any(|row| row.contains("◦ check the path")),
        "{rows:?}"
    );
}

#[test]
fn an_empty_final_message_keeps_what_streamed() {
    let mut app = app(40);
    let streamed = "First paragraph is done.\n\nSecond paragraph was on screen";
    let scroll = stream_blocks(&mut app, &[text(streamed)], Vec::new());
    let rows = agree(&app, scroll);
    assert!(
        rows.iter()
            .any(|row| row.contains("Second paragraph was on screen")),
        "{rows:?}"
    );
}

#[test]
fn thought_paragraphs_keep_their_blank_rows() {
    let mut app = app(40);
    app.cycle_mode();
    let thought = "First I read the file.\n\nThen I check the tests.\n\nFinally I decide.";
    let scroll = stream_blocks(
        &mut app,
        &[thinking(thought), text("Done.")],
        vec![thinking(thought), text("Done.")],
    );
    let rows = agree(&app, scroll);
    let first = rows.iter().position(|row| row.contains("First I read"));
    let then = rows.iter().position(|row| row.contains("Then I check"));
    assert_eq!(first.map(|at| at + 2), then, "{rows:?}");
    assert_eq!(
        first.and_then(|at| rows.get(at + 1)).map(String::as_str),
        Some("")
    );
}

#[test]
fn a_thought_after_prose_commits_below_it() {
    let mut app = app(40);
    let blocks = [
        text("Let me check the config."),
        thinking("The config has a typo."),
        text("Found it: a typo."),
    ];
    app.cycle_mode();
    let scroll = stream_blocks(&mut app, &blocks, blocks.to_vec());
    let rows = agree(&app, scroll);
    let at = |needle: &str| rows.iter().position(|row| row.contains(needle));
    assert!(at("Let me check") < at("config has a typo"), "{rows:?}");
    assert!(at("config has a typo") < at("Found it"), "{rows:?}");
}

#[test]
fn two_text_blocks_are_two_paragraphs() {
    let mut app = app(40);
    let blocks = [text("One block."), text("Another block.")];
    let scroll = stream_blocks(&mut app, &blocks, blocks.to_vec());
    let rows = agree(&app, scroll);
    assert!(
        !rows.iter().any(|row| row.contains("block. Another")),
        "{rows:?}"
    );
}

fn todo_step(app: &mut App) {
    common::tool_ended(
        app,
        ("t1", "todo"),
        "Todos 0/3\n1. parse",
        false,
        json!(null),
    );
}

#[test]
fn two_messages_never_merge_in_the_rebuild() {
    let mut app = app(40);
    let mut scroll = stream(&mut app, "Let me plan the work.");
    todo_step(&mut app);
    scroll.extend(flat(&app.take_commits()));
    scroll.extend(stream(&mut app, "Starting with the parser."));
    let rows = agree(&app, scroll);
    assert!(
        !rows.iter().any(|row| row.contains("work.Starting")),
        "{rows:?}"
    );
}

#[test]
fn prose_then_a_tool_card_is_spaced_the_same_in_the_rebuild() {
    let mut app = app(40);
    common::tool_ended(&mut app, ("t0", "todo"), "Todos 3/3", false, json!(null));
    let mut scroll = flat(&app.take_commits());
    scroll.extend(stream(
        &mut app,
        "Here is a longer answer paragraph.\n\nWith a second paragraph.",
    ));
    app.reduce_agent(AgentEvent::ToolExecutionStart {
        tool_call_id: "t1".to_owned(),
        tool_name: "bash".to_owned(),
        args: json!({"command": "cargo test"}),
    });
    common::tool_ended(&mut app, ("t1", "bash"), "ok\nok\nok", false, json!(null));
    scroll.extend(flat(&app.take_commits()));
    let rows = agree(&app, scroll);
    let prose = rows
        .iter()
        .position(|row| row.contains("With a second paragraph."))
        .unwrap_or(0);
    let parting = rows.get(prose + 1).map(String::as_str).unwrap_or_default();
    assert!(
        parting.is_empty(),
        "one blank parts the card from the prose, and no rule: {rows:?}"
    );
    assert_eq!(
        rows.get(prose + 2).map(String::as_str),
        Some("$ cargo test"),
        "{rows:?}"
    );
}

/// A fence nested in a list item commits line by line like a top-level one, so the live tail
/// never holds the whole block.
#[test]
fn a_fence_inside_a_list_item_commits_as_it_streams() {
    let mut app = app(40);
    let code: String = (0..60).map(|i| format!("   let x{i} = {i};\n")).collect();
    let source = format!("1. Run:\n\n   ```rust\n{code}   ```\n2. Then check it.\n");
    let mut scroll = Vec::new();
    app.reduce_agent(AgentEvent::MessageStart {
        message: assistant(Vec::new(), StopReason::Stop),
    });
    let half = source.find("x40").unwrap_or(source.len());
    for end in 1..=half {
        app.reduce_agent(AgentEvent::MessageUpdate {
            assistant_message_event: AssistantMessageEvent::Start {
                partial: assistant(vec![text(&source[..end])], StopReason::Stop),
            },
        });
        scroll.extend(flat(&app.take_commits()));
    }
    assert!(
        scroll.iter().any(|row| row.contains("let x30 = 30;")),
        "line 30 is committed before line 40 arrives: {scroll:?}"
    );
    for end in half + 1..=source.len() {
        app.reduce_agent(AgentEvent::MessageUpdate {
            assistant_message_event: AssistantMessageEvent::Start {
                partial: assistant(vec![text(&source[..end])], StopReason::Stop),
            },
        });
        scroll.extend(flat(&app.take_commits()));
    }
    app.reduce_agent(AgentEvent::MessageEnd {
        message: assistant(vec![text(&source)], StopReason::Stop),
    });
    scroll.extend(flat(&app.take_commits()));
    let rows = agree(&app, scroll);
    assert!(
        rows.iter().any(|row| row.contains("2. Then check it.")),
        "{rows:?}"
    );
}

/// The live region as painted: every row of the chat at 80 columns.
fn live_rows(app: &mut App) -> Vec<String> {
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    let layout = yi_tui::render::layout_chat(app, None, None, u16::MAX);
    let area = Rect::new(0, 0, 80, layout.rows().min(40));
    let mut buffer = Buffer::empty(area);
    yi_tui::render::paint_chat(app, &layout, &mut buffer, area);
    (0..area.height)
        .map(|y| {
            (0..80)
                .map(|x| buffer.cell((x, y)).map_or(" ", |cell| cell.symbol()))
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}

/// Incident: `**bol` drew its asterisks until the closer arrived, then the row shifted left;
/// a closer after the tail's trailing space closed nothing, so it flickered once per word.
#[test]
fn an_open_span_renders_closed_while_it_streams() {
    for (partial, shown) in [
        ("Body text **bol and `cod", "Body text bol and cod"),
        ("Body text **bold wor ", "Body text bold wor"),
    ] {
        let mut app = app(40);
        app.reduce_agent(AgentEvent::MessageStart {
            message: assistant(Vec::new(), StopReason::Stop),
        });
        app.reduce_agent(AgentEvent::MessageUpdate {
            assistant_message_event: AssistantMessageEvent::Start {
                partial: assistant(vec![text(partial)], StopReason::Stop),
            },
        });
        let rows = live_rows(&mut app);
        assert!(rows.iter().any(|row| row.ends_with(shown)), "{rows:?}");
    }
}

/// A pane reads the history every frame; the rows a slice commits extend the message's
/// cached rows instead of re-rendering it, and must equal what a fresh render gives.
#[test]
fn a_pane_reading_every_frame_sees_the_fresh_render() {
    let source = "Intro paragraph.\n\n```rust\nfn a() {}\nfn b() {}\n```\n\nAfter **the** fence.\n\n- one\n- two\n";
    let mut app = app(40);
    app.reduce_agent(AgentEvent::MessageStart {
        message: assistant(Vec::new(), StopReason::Stop),
    });
    for end in 1..=source.len() {
        app.reduce_agent(AgentEvent::MessageUpdate {
            assistant_message_event: AssistantMessageEvent::Start {
                partial: assistant(vec![text(&source[..end])], StopReason::Stop),
            },
        });
        let _ = app.reflowed(2_000);
    }
    app.reduce_agent(AgentEvent::MessageEnd {
        message: assistant(vec![text(source)], StopReason::Stop),
    });
    let cached = flat(&app.reflowed(2_000));
    let mut fresh = self::app(40);
    let _ = stream(&mut fresh, source);
    assert_eq!(cached, flat(&fresh.reflowed(2_000)));
}

/// A thought sliced before the switch to `normal` renders as one count row there; a pane that
/// read in between must not append the last slice's count as a second row.
#[test]
fn a_thought_sliced_then_collapsed_counts_once() {
    let mut app = app(40);
    app.reduce_agent(AgentEvent::MessageStart {
        message: assistant(Vec::new(), StopReason::Stop),
    });
    let update = |app: &mut App, said: &str| {
        app.reduce_agent(AgentEvent::MessageUpdate {
            assistant_message_event: AssistantMessageEvent::Start {
                partial: assistant(vec![thinking(said)], StopReason::Stop),
            },
        });
    };
    update(&mut app, "First I read the file.\n\nThen I check");
    while app.mode() != TranscriptMode::Normal {
        app.cycle_mode();
    }
    let _ = app.reflowed(2_000);
    let whole = "First I read the file.\n\nThen I check the tests.";
    update(&mut app, whole);
    app.reduce_agent(AgentEvent::MessageEnd {
        message: assistant(vec![thinking(whole), text("Done.")], StopReason::Stop),
    });
    let rows = flat(&app.reflowed(2_000));
    let counts: Vec<String> = rows.iter().filter_map(|row| thought_size(row)).collect();
    assert_eq!(counts, ["47 chars"], "{rows:?}");
}

/// The size a folded thought's `∴` note carries, on the first row of the call it led to, on
/// the answer's rule or on a row of its own: `$ ls   ∴ 24s · 338 chars  2 lines` reads `338 chars`.
fn thought_size(row: &str) -> Option<String> {
    let (_, note) = row.split_once('∴')?;
    let note = note.split("  ").next().unwrap_or_default();
    let note = note.trim_end().trim_end_matches('─').trim_end();
    (note.split(" · ").map(str::trim))
        .find(|part| part.ends_with(" chars") || part.ends_with(" char"))
        .map(str::to_owned)
}

// Round two: the refute pass over the first fixes.

#[test]
fn a_nested_fence_keeps_its_item_around_it() {
    for source in [
        "1. Run:\n\n   ```sh\n   cargo test\n   ```\n\n   This runs the suite.\n\n2. Next step.\n",
        "- a\n\n  ```\n  x\n  ```\n\n  more item text\n\nafter\n",
        "- a\n\n  ```\n  x\n  ```\n\n  - sub\n\nafter\n",
        "1. first\n\n  ```\n  code line one\n  code line two\n  ```\n\nafter text\n",
        "- a\n\n   ```\n   code\n   ```\n\nafter\n",
        "1. Run:\n\n   ```\n\tfoo\n   bar\n   ```\n\nDone.\n",
        "1. Run:\n\n   ```\n   code\n   ```\n1. Then check it.\n",
    ] {
        let mut app = app(40);
        let scroll = stream(&mut app, source);
        let (scroll, reflow) = both(&app, scroll);
        assert_eq!(scroll, reflow, "{source:?}");
    }
}

#[test]
fn a_tab_indented_fence_is_indented_code() {
    let mut app = app(40);
    let scroll = stream(
        &mut app,
        "Code:\n\n\t```rust\n\tlet a = 1;\n\tlet b = 2;\n\t```\n\nDone here.\n",
    );
    let rows = agree(&app, scroll);
    let openers = rows.iter().filter(|row| row.contains("```rust")).count();
    assert_eq!(openers, 1, "{rows:?}");
}

#[test]
fn ordinary_text_never_reads_as_an_open_span() {
    for source in [
        "Search files matching *.rs in the crate",
        "Search every **/*.ts file under src",
        "The method (_private) is internal",
        "Type the ` character",
    ] {
        let mut app = app(40);
        app.reduce_agent(AgentEvent::MessageStart {
            message: assistant(Vec::new(), StopReason::Stop),
        });
        app.reduce_agent(AgentEvent::MessageUpdate {
            assistant_message_event: AssistantMessageEvent::Start {
                partial: assistant(vec![text(source)], StopReason::Stop),
            },
        });
        let rows = live_rows(&mut app);
        assert!(rows.iter().any(|row| row.contains(source)), "{rows:?}");
    }
}

/// Incident: a long item or quote had no break to cut at, so its top left the screen and
/// reached scrollback only when the block ended.
#[test]
fn a_long_list_item_or_quote_commits_while_it_streams() {
    for lead in ["- ", "> ", "1. "] {
        let source = format!(
            "{lead}{}\n\nafter\n",
            "lorem ipsum dolor sit amet ".repeat(60)
        );
        let mut app = app(12);
        app.reduce_agent(AgentEvent::MessageStart {
            message: assistant(Vec::new(), StopReason::Stop),
        });
        let mut scroll = Vec::new();
        let half = source.len() / 2;
        for end in 1..=half {
            app.reduce_agent(AgentEvent::MessageUpdate {
                assistant_message_event: AssistantMessageEvent::Start {
                    partial: assistant(vec![text(&source[..end])], StopReason::Stop),
                },
            });
            scroll.extend(flat(&app.take_commits()));
        }
        assert!(
            scroll.iter().any(|row| row.contains("lorem")),
            "{lead:?} committed nothing mid-block: {scroll:?}"
        );
        for end in half + 1..=source.len() {
            app.reduce_agent(AgentEvent::MessageUpdate {
                assistant_message_event: AssistantMessageEvent::Start {
                    partial: assistant(vec![text(&source[..end])], StopReason::Stop),
                },
            });
            scroll.extend(flat(&app.take_commits()));
        }
        app.reduce_agent(AgentEvent::MessageEnd {
            message: assistant(vec![text(&source)], StopReason::Stop),
        });
        scroll.extend(flat(&app.take_commits()));
        let (scroll, reflow) = both(&app, scroll);
        assert_eq!(scroll, reflow, "{lead:?}");
    }
}

#[test]
fn an_empty_thought_between_texts_keeps_them_apart() {
    for between in ["\n", ""] {
        let mut app = app(40);
        let blocks = [text("Said first."), thinking(between), text("Said second.")];
        let scroll = stream_blocks(&mut app, &blocks, blocks.to_vec());
        let rows = agree(&app, scroll);
        assert!(
            !rows.iter().any(|row| row.contains("first.Said")),
            "{rows:?}"
        );
    }
}

/// Incident: a console pane replays through the pane's retain-only path, which never sealed,
/// so two assistant entries merged into one cell.
#[test]
fn a_replayed_session_keeps_messages_apart() {
    for pane in [false, true] {
        replayed_messages_stay_apart(pane);
    }
}

fn replayed_messages_stay_apart(pane: bool) {
    let mut app = app(40);
    if pane {
        app.set_pane();
    }
    let message = |id: &str, seq: u64, said: &str| yi_types::entry::Entry::Message {
        id: id.to_owned(),
        message: assistant(vec![text(said)], StopReason::Stop),
        terminate: None,
        parent_id: None,
        seq,
        timestamp: 0,
    };
    app.replay_entries(&[
        message("a1", 1, "Let me plan the work."),
        message("a2", 2, "Starting with the parser."),
    ]);
    let rows = flat(&app.reflowed(200));
    assert!(
        !rows.iter().any(|row| row.contains("work.Starting")),
        "pane {pane}: {rows:?}"
    );
}

/// Dies when a host-attributed turn inherits the last turn's withheld draft: the appended answer
/// of a mail-started turn removed a draft that belonged to the turn before it.
#[test]
fn a_host_turn_never_takes_back_the_previous_turns_draft() {
    use yi_types::entry::Entry;
    use yi_types::message::{Attribution, HostSource, UserContent};
    let entry = |seq: u64, message: AgentMessage| Entry::Message {
        id: format!("e{seq}"),
        message,
        terminate: None,
        parent_id: None,
        seq,
        timestamp: 0,
    };
    let mut appended = assistant(vec![text("Later answer.")], StopReason::Stop);
    if let AgentMessage::Assistant { usage, .. } = &mut appended {
        *usage = Usage::unknown();
    }
    let mut app = app(40);
    app.replay_entries(&[
        entry(
            1,
            AgentMessage::User {
                content: UserContent::Text("go".to_owned()),
                timestamp: 1,
                attribution: Attribution::User,
            },
        ),
        entry(
            2,
            assistant(
                vec![text("Draft one."), answer_call(Some("Body one."))],
                StopReason::ToolUse,
            ),
        ),
        entry(
            3,
            AgentMessage::ToolResult {
                tool_call_id: "call_answer".to_owned(),
                tool_name: "answer".to_owned(),
                content: vec![text("held")],
                details: None,
                usage: None,
                added_tool_names: None,
                is_error: false,
                timestamp: 1,
            },
        ),
        entry(
            4,
            AgentMessage::User {
                content: UserContent::Text("mail arrived".to_owned()),
                timestamp: 2,
                attribution: Attribution::Host(HostSource::Mail),
            },
        ),
        entry(5, appended),
    ]);
    let rows = flat(&app.reflowed(200));
    assert!(
        rows.iter().any(|row| row.contains("Draft one.")),
        "{rows:?}"
    );
}

#[test]
fn a_forced_cut_never_opens_a_slice_on_a_block_marker() {
    let cases = [
        (" - ", 12, 80),
        (" 2024. ", 6, 12),
        (" 2024. ", 6, 20),
        (" 3) ", 6, 12),
    ];
    for (piece, rows, width) in cases {
        let mut app = app(rows);
        app.set_width(width);
        let source: String = (0..120)
            .map(|i| format!("r{i}{piece}"))
            .chain(std::iter::once("end.\n".to_owned()))
            .collect();
        let scroll = stream(&mut app, &source);
        let rows = agree(&app, scroll);
        assert!(!rows.iter().any(|row| row.contains('‣')), "{rows:?}");
    }
}

/// Only a retried stream's repeated error folds; a notice the host says twice shows twice.
#[test]
fn a_repeated_host_notice_still_shows() {
    let mut app = app(40);
    app.notice("/undo: the current turn is still running");
    app.notice("/undo: the current turn is still running");
    let rows = flat(&app.reflowed(200));
    let shown = rows.iter().filter(|row| row.contains("/undo")).count();
    assert_eq!(shown, 2, "{rows:?}");
}

/// Markdown shapes a model writes, joined at random: the generator behind the fixtures above.
const PIECES: &[&str] = &[
    "Plain words here and there. ",
    "More text with **bold words** inside. ",
    "A `code span` too. ",
    "\n\n",
    "\n",
    "- item one\n",
    "- item two with more words to wrap around the edge\n",
    "  - nested child\n",
    "1. first\n",
    "2. second\n",
    "1. lazy\n",
    "> quoted text line\n",
    "```rust\nfn main() {}\nlet x = 1;\n```\n",
    "   ```sh\n   cargo test\n   ```\n",
    "## Heading\n",
    "| a | b |\n|---|---|\n| 1 | 2 |\n",
    "word - word - word ",
    "\n\n   continued item text\n",
    "lorem ipsum dolor sit amet consectetur adipiscing elit ",
    "*.rs and **/*.ts globs ",
    "snake_case_name ",
    "---\n",
    "\t```\n\tcode\n\t```\n",
    "10. ten\n",
    "1) paren\n",
    "> - quoted item\n",
    "Vec<String> and <br> tags ",
    "line\r\n",
    "**open bold ",
    "`open code ",
    "# Title\n",
    "    indented code\n",
    "~~~\ntilde\n~~~\n",
    "- [ ] task\n",
    "***\n",
    "Setext\n===\n",
    "a | b\n-- | --\nc | d\n",
];

/// Headings, bold lines and what a model writes under them.
const HEADED: &[&str] = &[
    "## Heading\n",
    "#### Small\n\n",
    "**Bold line**\n",
    "**Bold line**\n\n",
    "**Lead** then words\n",
    "\n",
    "\n\n",
    "lorem ipsum dolor sit amet consectetur adipiscing elit ",
    "- item one\n",
    "1. first\n",
    "```rust\nfn main() {}\nlet x = 1;\n```\n",
    "> quoted text line\n",
    "| a | b |\n|---|---|\n| 1 | 2 |\n",
    "---\n",
];

fn next(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    *state >> 33
}

/// Two thousand generated streams at random heights and widths: scrollback equals its rebuild
/// in all but the known seeds, where text still to arrive re-reads text already cut (a span
/// closed later, a tab-indented fence in an item). A new mismatch or a fixed one both fail.
#[test]
fn generated_streams_rebuild_as_they_scrolled() {
    assert_eq!(parted(PIECES), [557, 855]);
}

/// Dies with a cut between a heading, or a line that is only bold, and the block it heads: the
/// slice below it opened on a blank row the rebuild does not have.
#[test]
fn a_heading_scrolls_away_against_the_block_it_heads() {
    assert_eq!(parted(HEADED), Vec::<u64>::new());
}

/// The seeds of two thousand streams whose scrollback is not their rebuild.
fn parted(pieces: &[&str]) -> Vec<u64> {
    let pick = |state: &mut u64, len: usize| usize::try_from(next(state)).unwrap_or(0) % len;
    let mut known = Vec::new();
    for seed in 0..2000u64 {
        let mut state = seed + 1;
        let count = 3 + pick(&mut state, 14);
        let source: String = (0..count)
            .map(|_| pieces[pick(&mut state, pieces.len())])
            .collect();
        let rows = [6, 12, 40][pick(&mut state, 3)];
        let width = [30, 60, 80, 120][pick(&mut state, 4)];
        let mut app = app(rows);
        app.set_width(width);
        let scroll = stream(&mut app, &source);
        let (scroll, reflow) = both(&app, scroll);
        if scroll != reflow {
            known.push(seed);
        }
    }
    known
}

/// Incident: a cut before `` `cargo test` `` escaped the backtick, and the stray one left
/// swallowed spaces into a code span (`cargo testand *emph* wordcargo`).
#[test]
fn a_cut_before_inline_code_or_emphasis_keeps_the_span() {
    for (width, rows) in [(30, 6), (40, 6), (50, 6), (60, 12)] {
        let mut app = app(rows);
        app.set_width(width);
        let source = format!("{}\n", "`cargo test` and *emph* word `a|b` ".repeat(40));
        let scroll = stream(&mut app, &source);
        let rows = agree(&app, scroll);
        assert!(
            !rows.iter().any(|row| row.contains(['`', '\\', '*'])),
            "{width}: {rows:?}"
        );
    }
}

/// A footer committed between two slices of one message splits it the same way in scrollback
/// and in the rebuild.
#[test]
fn a_cell_committed_mid_message_splits_it_alike() {
    let mut app = app(40);
    app.reduce_agent(AgentEvent::MessageStart {
        message: assistant(Vec::new(), StopReason::Stop),
    });
    let first = "First paragraph here.\n\nSecond";
    let mut scroll = Vec::new();
    for end in 1..=first.len() {
        app.reduce_agent(AgentEvent::MessageUpdate {
            assistant_message_event: AssistantMessageEvent::Start {
                partial: assistant(vec![text(&first[..end])], StopReason::Stop),
            },
        });
        scroll.extend(flat(&app.take_commits()));
    }
    app.notice("a footer between the slices");
    scroll.extend(flat(&app.take_commits()));
    let whole = "First paragraph here.\n\nSecond paragraph.\n\nThird one.";
    for end in first.len() + 1..=whole.len() {
        app.reduce_agent(AgentEvent::MessageUpdate {
            assistant_message_event: AssistantMessageEvent::Start {
                partial: assistant(vec![text(&whole[..end])], StopReason::Stop),
            },
        });
        scroll.extend(flat(&app.take_commits()));
    }
    app.reduce_agent(AgentEvent::MessageEnd {
        message: assistant(vec![text(whole)], StopReason::Stop),
    });
    scroll.extend(flat(&app.take_commits()));
    agree(&app, scroll);
}

/// A stream that never ended leaves nothing that hides the next message's blocks.
#[test]
fn an_unended_stream_does_not_hide_the_next_message() {
    let mut app = app(40);
    let blocks = [text("Said first."), thinking("then"), text("Said second.")];
    app.reduce_agent(AgentEvent::MessageStart {
        message: assistant(Vec::new(), StopReason::Stop),
    });
    app.reduce_agent(AgentEvent::MessageUpdate {
        assistant_message_event: AssistantMessageEvent::Start {
            partial: assistant(blocks.to_vec(), StopReason::Stop),
        },
    });
    let scroll = stream(&mut app, "The next answer.");
    assert!(
        scroll.iter().any(|row| row.contains("The next answer.")),
        "{scroll:?}"
    );
}

#[test]
fn a_nested_fence_closed_deeper_than_it_opened_ends_there() {
    let mut app = app(40);
    let source =
        "1. Run:\n\n   ```sh\n   cargo test\n     ```\n\n   After the fence.\n\n2. Next.\n";
    let scroll = stream(&mut app, source);
    let rows = agree(&app, scroll);
    assert!(
        rows.iter().any(|row| row.trim() == "After the fence."),
        "{rows:?}"
    );
}

/// A thought's committed rows extend its cached rows as prose's do, and match a fresh render.
#[test]
fn a_pane_reading_a_thought_every_frame_sees_the_fresh_render() {
    let thought = "First I read the file.\n\n- one\n- two\n\nThen I check the tests.\n\nDone.";
    let mut app = app(40);
    app.cycle_mode();
    app.reduce_agent(AgentEvent::MessageStart {
        message: assistant(Vec::new(), StopReason::Stop),
    });
    for end in 1..=thought.len() {
        app.reduce_agent(AgentEvent::MessageUpdate {
            assistant_message_event: AssistantMessageEvent::Start {
                partial: assistant(vec![thinking(&thought[..end])], StopReason::Stop),
            },
        });
        let _ = app.reflowed(2_000);
    }
    app.reduce_agent(AgentEvent::MessageEnd {
        message: assistant(vec![thinking(thought)], StopReason::Stop),
    });
    let cached = flat(&app.reflowed(2_000));
    let mut fresh = self::app(40);
    fresh.cycle_mode();
    let _ = stream_blocks(&mut fresh, &[thinking(thought)], vec![thinking(thought)]);
    assert_eq!(cached, flat(&fresh.reflowed(2_000)));
}

/// A thought streaming a long fence shows the fence's last lines, drawn from its tail alone.
#[test]
fn a_thought_in_an_open_fence_shows_its_last_lines() {
    let code: String = (0..300).map(|i| format!("let x{i} = {i};\n")).collect();
    let thought = format!("Plan:\n\n```rust\n{code}");
    let mut app = app(40);
    app.cycle_mode();
    app.reduce_agent(AgentEvent::MessageStart {
        message: assistant(Vec::new(), StopReason::Stop),
    });
    app.reduce_agent(AgentEvent::MessageUpdate {
        assistant_message_event: AssistantMessageEvent::Start {
            partial: assistant(vec![thinking(&thought)], StopReason::Stop),
        },
    });
    let rows = live_rows(&mut app);
    assert!(
        rows.iter().any(|row| row.contains("let x299 = 299;")),
        "{rows:?}"
    );
    assert!(
        rows.iter().any(|row| row.contains("let x285 = 285;")),
        "{rows:?}"
    );
}

/// Dies on the old default, whose live tail held half the screen and committed the thought a
/// paragraph at a time, so reasoning filled scrollback; the parser sits eight rows down.
#[test]
fn a_live_thought_window_never_outgrows_its_rows_below_a_viewport_offset() -> TestResult {
    use std::io::Write;
    let mut backend = common::VT100Backend::with_scrollback(80, 32, 400);
    backend.write_all(b"\n\n\n\n\n\n\n\n")?;
    let mut terminal = yi_tui::terminal::Terminal::new(backend, 6)?;
    let mut app = app(32);
    app.set_clock(yi_tui::motion::Clock::Fixed(std::time::Instant::now()));
    let budget = yi_tui::budget::thought_rows(32);
    let thought: String = (1..=30)
        .map(|n| format!("Step {n}: weigh the next part of the plan.\n\n"))
        .collect();
    app.reduce_agent(AgentEvent::AgentStart);
    let (mut cut, mut held, mut head) = (0, 0, None);
    while cut < thought.len() {
        cut = (cut + 29).min(thought.len());
        let said = thought.get(..cut).ok_or("an ASCII thought cuts anywhere")?;
        app.reduce_agent(AgentEvent::MessageUpdate {
            assistant_message_event: AssistantMessageEvent::Start {
                partial: assistant(vec![thinking(said)], StopReason::Stop),
            },
        });
        app.advance_clock(std::time::Duration::from_secs(1));
        yi_tui::render::draw(&mut app, &mut terminal, None);
        let screen = terminal.backend();
        let reasoning = screen
            .transcript()
            .iter()
            .filter(|row| row.contains("Step "))
            .count();
        assert!(
            reasoning <= budget,
            "{reasoning} reasoning rows reached the terminal"
        );
        let (window, rows) = live_window(screen, 32)?;
        assert!(window.len() <= budget, "over {budget} rows: {rows:#?}");
        assert!(window.len() >= held, "shrank from {held} rows: {rows:#?}");
        held = window.len();
        head = rows
            .into_iter()
            .find(|row| row.starts_with("  thinking · "));
    }
    assert_eq!(held, budget, "a thirty-step thought fills its window");
    let head = head.ok_or("no head row")?;
    assert!(
        head.trim_end()
            .ends_with(&format!(" · last {budget} rows · ctrl+o")),
        "the cut window names itself: {head:?}"
    );
    app.reduce_agent(AgentEvent::MessageEnd {
        message: assistant(vec![thinking(&thought)], StopReason::Stop),
    });
    // A folded thought is held for what it led to; the turn's end lands it.
    app.reduce_agent(AgentEvent::AgentEnd {
        messages: Vec::new(),
        reason: None,
    });
    yi_tui::render::draw(&mut app, &mut terminal, None);
    let transcript = terminal.backend().transcript();
    let folds: Vec<&String> = (transcript.iter())
        .filter(|row| row.contains('∴'))
        .collect();
    assert_eq!(folds.len(), 1, "one fold row: {transcript:#?}");
    assert!(
        folds
            .iter()
            .all(|row| row.trim() == "∴ thought · 45s · 1.2k chars"),
        "{folds:?}"
    );
    assert!(
        !transcript
            .iter()
            .any(|row| row.contains("Step ") || row.contains("thinking ·")),
        "the settled thought left its body behind: {transcript:#?}"
    );
    Ok(())
}

/// A recorded session's twelve thoughts, 72 to 2,954 characters, replayed through the reducer:
/// each is counted once in a `∴` note, sized from the session's text, and no body commits.
#[test]
fn every_recorded_thought_settles_as_one_counted_row() -> TestResult {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/sessions/01a0d6e4.jsonl"
    );
    let thoughts: Vec<String> = common::session::session_entries(&std::fs::read_to_string(path)?)?
        .into_iter()
        .filter_map(|message| match message {
            AgentMessage::Assistant { content, .. } => Some(content),
            _ => None,
        })
        .flatten()
        .filter_map(|block| match block {
            Content::Thinking { thinking, .. } if !thinking.trim().is_empty() => Some(thinking),
            _ => None,
        })
        .collect();
    let mut app = app(40);
    common::replay_stream(&mut app, std::path::Path::new(path))?;
    let rows = flat(&app.take_commits());
    let folds: Vec<String> = rows.iter().filter_map(|row| thought_size(row)).collect();
    let size = |chars: usize| match chars {
        0..1000 => format!("{chars} chars"),
        _ => format!("{}.{}k chars", chars / 1000, chars % 1000 / 100),
    };
    // Each note counts one run of thoughts in order, a run with no card between them summed as
    // one joined text; the notes together count every thought exactly once.
    let mut reach = vec![0];
    for fold in &folds {
        let mut next = Vec::new();
        for &from in &reach {
            for to in from + 1..=thoughts.len() {
                let run = thoughts.get(from..to).ok_or("run in range")?;
                if size(run.join("\n\n").chars().count()) == *fold && !next.contains(&to) {
                    next.push(to);
                }
            }
        }
        reach = next;
    }
    assert!(
        reach.contains(&thoughts.len()),
        "the notes {folds:?} do not count the {} thoughts once each",
        thoughts.len()
    );
    assert!(folds.len() > 1, "{folds:?}");
    for thought in &thoughts {
        let opening: String = thought.chars().take(40).collect();
        assert!(
            !rows.iter().any(|row| row.contains(opening.trim())),
            "the thought's body committed: {opening:?}"
        );
    }
    assert!(
        folds.iter().any(|fold| fold.ends_with("k chars")),
        "the 2,954-char thought is counted in thousands: {folds:#?}"
    );
    Ok(())
}

/// The live thought window's rows under its `thinking ·` head, and every screen row.
fn live_window(
    screen: &common::VT100Backend,
    height: u16,
) -> Result<(Vec<String>, Vec<String>), Box<dyn std::error::Error>> {
    let rows: Vec<String> = (0..height).map(|row| screen.row_text(row)).collect();
    let head = (rows.iter().position(|row| row.starts_with("  thinking · ")))
        .ok_or_else(|| format!("no head row: {rows:#?}"))?;
    let mut window: Vec<String> = (rows.iter().skip(head + 1))
        .take_while(|row| !row.contains("[esc] interrupt") && !row.starts_with(" ╭"))
        .cloned()
        .collect();
    while window.last().is_some_and(|row| row.trim().is_empty()) {
        window.pop();
    }
    Ok((window, rows))
}

/// Streams `thought` a few chars a frame on a 32-row screen and returns the window's rows each
/// frame, so a test reads the window the reader watched grow.
fn window_frames(thought: &str) -> Result<Vec<Vec<String>>, Box<dyn std::error::Error>> {
    let backend = common::VT100Backend::with_scrollback(80, 32, 400);
    let mut terminal = yi_tui::terminal::Terminal::new(backend, 6)?;
    let mut app = app(32);
    app.reduce_agent(AgentEvent::AgentStart);
    let mut frames = Vec::new();
    let ends: Vec<usize> = (thought.char_indices().map(|(at, _)| at).skip(1))
        .step_by(23)
        .chain([thought.len()])
        .collect();
    for end in ends {
        let said = thought.get(..end).ok_or("a char boundary cuts")?;
        app.reduce_agent(AgentEvent::MessageUpdate {
            assistant_message_event: AssistantMessageEvent::Start {
                partial: assistant(vec![thinking(said)], StopReason::Stop),
            },
        });
        yi_tui::render::draw(&mut app, &mut terminal, None);
        frames.push(live_window(terminal.backend(), 32)?.0);
    }
    Ok(frames)
}

/// Dies on a window sized in bytes: kana, Cyrillic and arrows are two and three bytes a char, so
/// a byte budget fed the window a third of its rows and its height jumped frame to frame.
#[test]
fn a_non_ascii_thought_window_never_shrinks_while_live() -> TestResult {
    let step = "計画の次の部分を検討し、出典と答えを照合してから結論を記録する→";
    let thought: String = (1..=12)
        .map(|n| format!("{n}. {}\n\n", step.repeat(10)))
        .collect();
    let budget = yi_tui::budget::thought_rows(32);
    let mut held = 0;
    for window in window_frames(&thought)? {
        assert!(window.len() >= held, "shrank from {held} rows: {window:#?}");
        held = window.len();
    }
    assert_eq!(held, budget, "a twelve-paragraph thought fills its window");
    Ok(())
}

/// Dies on a line-start snap past a long line: the window kept only the short line after it,
/// a third of its rows, and its height dropped mid-thought.
#[test]
fn a_thought_window_holds_its_rows_past_one_long_line() -> TestResult {
    let thought = format!("{}\n{}", "weigh ".repeat(150), "check ".repeat(70));
    let budget = yi_tui::budget::thought_rows(32);
    let mut held = 0;
    for window in window_frames(&thought)? {
        assert!(window.len() >= held, "shrank from {held} rows: {window:#?}");
        held = window.len();
    }
    assert_eq!(held, budget, "a long line and its tail fill the window");
    Ok(())
}

/// Dies on a cut inside a closed code block: the closer was read as an opener, so the prose
/// after it drew as code with its markup bare (`**done**`) instead of as `done`; a `~~~` fence
/// is the same block under the other marker.
#[test]
fn a_window_cut_inside_a_closed_fence_still_reads_the_prose_after_it() -> TestResult {
    let code: String = (1..=60)
        .map(|n| format!("let step_{n} = plan[{n}];\n"))
        .collect();
    for mark in ["```", "~~~"] {
        let thought =
            format!("Reading the plan.\n\n{mark}rust\n{code}{mark}\n\nAll **done** now.\n");
        let frames = window_frames(&thought)?;
        let last = frames.last().ok_or("no frame")?;
        let after = (last.iter().find(|row| row.contains("done")))
            .ok_or_else(|| format!("{mark}: no closing prose: {last:#?}"))?;
        assert_eq!(after.trim(), "All done now.", "{mark}: {last:#?}");
    }
    Ok(())
}

/// Draws every frame on a real screen and returns its committed rows, trimmed, with the row
/// the reflowed transcript opens on as the first.
fn committed_from(
    screen: &common::VT100Backend,
    first: &str,
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let rows: Vec<String> = (screen.transcript().iter())
        .map(|row| row.trim_end().to_owned())
        .collect();
    let at = (rows.iter().position(|row| row == first))
        .ok_or_else(|| format!("no {first:?} on screen: {rows:#?}"))?;
    Ok(rows.into_iter().skip(at).collect())
}

/// Dies when a fold lands twice, or a separator history does not have follows it: `verbose`
/// committed a slice of a live thought, the reader cycled out mid-thought, the rest folded, and
/// a card committed after; the screen must hold what a rebuild of the transcript holds, row for row.
#[test]
fn cycling_out_of_verbose_mid_thought_leaves_scrollback_as_the_rebuild() -> TestResult {
    let thought = "First step of it.\n\nSecond step of it.\n\nThird step of it.\n";
    for target in [TranscriptMode::Normal, TranscriptMode::Thinking] {
        let backend = common::VT100Backend::with_scrollback(80, 24, 400);
        let mut terminal = yi_tui::terminal::Terminal::new(backend, 3)?;
        let mut app = app(24);
        while app.mode() != TranscriptMode::Verbose {
            app.cycle_mode();
        }
        let update = |said: &str| AgentEvent::MessageUpdate {
            assistant_message_event: AssistantMessageEvent::Start {
                partial: assistant(vec![thinking(said)], StopReason::Stop),
            },
        };
        app.reduce_agent(AgentEvent::AgentStart);
        app.reduce_agent(update(
            thought.get(..38).ok_or("an ASCII thought cuts anywhere")?,
        ));
        yi_tui::render::draw(&mut app, &mut terminal, None);
        while app.mode() != target {
            app.cycle_mode();
        }
        yi_tui::render::draw(&mut app, &mut terminal, None);
        app.reduce_agent(update(thought));
        app.reduce_agent(AgentEvent::MessageEnd {
            message: assistant(vec![thinking(thought)], StopReason::Stop),
        });
        yi_tui::render::draw(&mut app, &mut terminal, None);
        app.reduce_agent(AgentEvent::ToolExecutionStart {
            tool_call_id: "b0".to_owned(),
            tool_name: "bash".to_owned(),
            args: json!({ "command": "seq 3" }),
        });
        common::tool_ended(
            &mut app,
            ("b0", "bash"),
            "1\n2\n3",
            false,
            json!({ "exitCode": 0 }),
        );
        app.reduce_agent(AgentEvent::AgentEnd {
            messages: Vec::new(),
            reason: None,
        });
        yi_tui::render::draw(&mut app, &mut terminal, None);
        let rebuilt = flat(&app.reflowed(400));
        let first = rebuilt.first().ok_or("an empty rebuild")?;
        let screen = committed_from(terminal.backend(), first)?;
        assert_eq!(
            screen.get(..rebuilt.len()),
            Some(&rebuilt[..]),
            "{target:?}: scrollback {screen:#?} rebuild {rebuilt:#?}"
        );
    }
    Ok(())
}

/// Dies on a rebuild that only a width change triggers: a settled card is sized by the height,
/// so a 24-row screen grown to 48 kept its four-row card where a rebuild shows eight.
#[test]
fn a_taller_screen_rebuilds_settled_cards_at_their_new_budget() -> TestResult {
    use ratatui::crossterm::event::Event as CtEvent;
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let backend = common::VT100Backend::with_scrollback(80, 24, 400);
    let mut terminal = yi_tui::terminal::Terminal::new(backend, 3)?;
    let mut app = app(24);
    let result: Vec<String> = (1..=40).map(|n| format!("row {n}")).collect();
    app.reduce_agent(AgentEvent::AgentStart);
    app.reduce_agent(AgentEvent::ToolExecutionStart {
        tool_call_id: "b0".to_owned(),
        tool_name: "bash".to_owned(),
        args: json!({ "command": "seq 40" }),
    });
    common::tool_ended(
        &mut app,
        ("b0", "bash"),
        &result.join("\n"),
        false,
        json!({ "exitCode": 0 }),
    );
    yi_tui::render::draw(&mut app, &mut terminal, None);
    let count = |screen: &common::VT100Backend, n: usize| {
        let needle = format!("… {n} more lines");
        screen.transcript().iter().any(|row| row.contains(&needle))
    };
    assert!(
        count(terminal.backend(), 36),
        "a 24-row screen keeps four rows"
    );
    terminal.backend_mut().resize(80, 48);
    yi_tui::input::handle_terminal_event(&mut app, &tx, CtEvent::Resize(80, 48));
    yi_tui::render::draw(&mut app, &mut terminal, None);
    std::thread::sleep(yi_tui::reflow::REFLOW_DEBOUNCE + std::time::Duration::from_millis(10));
    yi_tui::render::draw(&mut app, &mut terminal, None);
    let rows = terminal.backend().transcript();
    assert!(
        count(terminal.backend(), 32),
        "a 48-row screen keeps eight: {rows:#?}"
    );
    assert!(
        !count(terminal.backend(), 36),
        "the four-row card is gone: {rows:#?}"
    );
    Ok(())
}

/// Dies on a cut that moves every frame: one long paragraph past the window's room was cut a
/// few chars further each frame and re-wrapped from a new first word, so every row shifted.
#[test]
fn a_long_paragraph_keeps_its_wrap_between_window_moves() -> TestResult {
    let words: Vec<String> = (1..=600).map(|n| format!("w{n}")).collect();
    let frames = window_frames(&words.join(" "))?;
    let held = |earlier: &[String], later: &[String]| {
        let settled = later
            .get(..later.len().saturating_sub(2))
            .unwrap_or_default();
        settled.is_empty() || earlier.windows(settled.len()).any(|run| run == settled)
    };
    let moved = (frames.windows(2))
        .filter(|pair| !held(&pair[0], &pair[1]))
        .count();
    assert!(
        moved.saturating_mul(4) <= frames.len(),
        "{moved} of {} frames re-wrapped the window",
        frames.len()
    );
    Ok(())
}

const BODY: &str = "First paragraph of the reply.\n\nSecond paragraph of the reply.\n\nThird.";

fn answer_call(text: Option<&str>) -> Content {
    let mut arguments = serde_json::Map::new();
    arguments.insert("summary".to_owned(), json!("Done: the reply."));
    if let Some(text) = text {
        arguments.insert("text".to_owned(), json!(text));
    }
    Content::ToolCall {
        id: "call_answer".to_owned(),
        name: "answer".to_owned(),
        arguments,
        thought_signature: None,
        namespace: None,
    }
}

/// Streams `BODY` as prose in its own turn, then ends the message on `call`; `accepted` runs the
/// answer tool with that verdict.
fn prose_then_answer(app: &mut App, call: Content, stop: StopReason, accepted: Option<bool>) {
    app.reduce_agent(AgentEvent::TurnStart);
    app.reduce_agent(AgentEvent::MessageStart {
        message: assistant(Vec::new(), StopReason::Stop),
    });
    for (at, ch) in BODY.char_indices() {
        let grown = BODY.get(..at + ch.len_utf8()).unwrap_or_default();
        app.reduce_agent(AgentEvent::MessageUpdate {
            assistant_message_event: AssistantMessageEvent::Start {
                partial: assistant(vec![text(grown)], StopReason::Stop),
            },
        });
    }
    let whole = vec![text(BODY), call];
    app.reduce_agent(AgentEvent::MessageUpdate {
        assistant_message_event: AssistantMessageEvent::Start {
            partial: assistant(whole.clone(), stop.clone()),
        },
    });
    app.reduce_agent(AgentEvent::MessageEnd {
        message: assistant(whole, stop),
    });
    if let Some(accepted) = accepted {
        answer_ran(app, accepted);
    }
}

fn answer_ran(app: &mut App, accepted: bool) {
    app.reduce_agent(AgentEvent::ToolExecutionStart {
        tool_call_id: "call_answer".to_owned(),
        tool_name: "answer".to_owned(),
        args: json!({}),
    });
    let said = if accepted {
        "Answer delivered; the turn ends."
    } else {
        "Refused: say more."
    };
    common::tool_ended(
        app,
        ("call_answer", "answer"),
        said,
        !accepted,
        serde_json::Value::Null,
    );
}

fn history_rows(app: &App, needle: &str) -> usize {
    flat(&app.reflowed(100_000))
        .iter()
        .filter(|row| row.contains(needle))
        .count()
}

/// Prose that streamed into scrollback before its `answer` body was accepted leaves it once the
/// loop appends the answer inside the same turn; that copy is the reply's one.
#[test]
fn an_accepted_answer_takes_back_the_prose_that_streamed_beside_it() {
    let mut app = app(40);
    app.reduce_agent(AgentEvent::AgentStart);
    prose_then_answer(
        &mut app,
        answer_call(Some(BODY)),
        StopReason::ToolUse,
        Some(true),
    );
    stream(&mut app, BODY);
    assert_eq!(history_rows(&app, "First paragraph"), 1);
    assert_eq!(history_rows(&app, "Third."), 1);
}

/// After the last word the loop fails the call yet still appends its answer: one copy.
#[test]
fn an_answer_appended_after_the_last_word_shows_once() {
    let mut app = app(40);
    app.reduce_agent(AgentEvent::AgentStart);
    prose_then_answer(
        &mut app,
        answer_call(Some(BODY)),
        StopReason::ToolUse,
        Some(false),
    );
    stream(&mut app, BODY);
    assert_eq!(history_rows(&app, "Third."), 1);
}

/// A refused answer leaves its prose whole, the tail that had not committed included.
#[test]
fn a_refused_answer_keeps_every_row_of_its_prose() {
    let mut app = app(40);
    app.reduce_agent(AgentEvent::AgentStart);
    prose_then_answer(
        &mut app,
        answer_call(Some(BODY)),
        StopReason::ToolUse,
        Some(false),
    );
    app.reduce_agent(AgentEvent::TurnStart);
    stream(&mut app, "Let me say more.");
    assert_eq!(history_rows(&app, "Third."), 1);
}

/// A refused body resubmitted by a summary alone is appended as the held draft, so both drafts
/// leave scrollback for it.
#[test]
fn a_resubmitted_draft_shows_once() {
    let mut app = app(40);
    app.reduce_agent(AgentEvent::AgentStart);
    prose_then_answer(
        &mut app,
        answer_call(Some(BODY)),
        StopReason::ToolUse,
        Some(false),
    );
    prose_then_answer(&mut app, answer_call(None), StopReason::ToolUse, Some(true));
    stream(&mut app, BODY);
    assert_eq!(history_rows(&app, "Third."), 1);
}

/// A message cut off mid-answer runs no answer, so the prose the reader saw stays, tail included.
#[test]
fn a_cut_off_answer_leaves_the_streamed_prose() {
    let mut app = app(40);
    app.reduce_agent(AgentEvent::AgentStart);
    prose_then_answer(&mut app, answer_call(Some(BODY)), StopReason::Length, None);
    assert_eq!(history_rows(&app, "Third."), 1);
}

/// A summary alone heads the prose beside it, so that prose is the body and stays whole.
#[test]
fn a_summary_only_answer_keeps_its_prose_as_the_body() {
    let mut app = app(40);
    app.reduce_agent(AgentEvent::AgentStart);
    prose_then_answer(&mut app, answer_call(None), StopReason::ToolUse, Some(true));
    stream(&mut app, "Done: the reply.");
    assert_eq!(history_rows(&app, "Third."), 1);
}

/// A focused child's reply committed while the parent streams is the child's, and the parent's
/// appended answer leaves it.
#[test]
fn an_accepted_answer_leaves_a_focused_childs_reply() {
    let mut app = app(40);
    app.set_focus(Some("sub-x".to_owned()));
    app.reduce_agent(AgentEvent::AgentStart);
    app.reduce_agent(AgentEvent::TurnStart);
    app.reduce_agent(AgentEvent::MessageStart {
        message: assistant(Vec::new(), StopReason::Stop),
    });
    app.reduce_child(
        "sub-x",
        AgentEvent::MessageEnd {
            message: assistant(vec![text("The child says hello.")], StopReason::Stop),
        },
    );
    let whole = vec![text(BODY), answer_call(Some(BODY))];
    app.reduce_agent(AgentEvent::MessageEnd {
        message: assistant(whole, StopReason::ToolUse),
    });
    answer_ran(&mut app, true);
    stream(&mut app, BODY);
    assert_eq!(history_rows(&app, "The child says hello."), 1);
}

/// A reply of its own turn that carries only `call`, so no prose streams beside it.
fn answer_alone(app: &mut App, call: Content) {
    app.reduce_agent(AgentEvent::TurnStart);
    app.reduce_agent(AgentEvent::MessageStart {
        message: assistant(Vec::new(), StopReason::Stop),
    });
    app.reduce_agent(AgentEvent::MessageEnd {
        message: assistant(vec![call], StopReason::ToolUse),
    });
    answer_ran(app, true);
}

/// A plain reply the stop check held is the draft a summary alone resubmits: one copy.
#[test]
fn a_held_plain_reply_resubmitted_by_a_summary_shows_once() {
    let mut app = app(40);
    app.reduce_agent(AgentEvent::AgentStart);
    app.reduce_agent(AgentEvent::TurnStart);
    stream(&mut app, BODY);
    answer_alone(&mut app, answer_call(None));
    stream(&mut app, BODY);
    assert_eq!(history_rows(&app, "Third."), 1);
}

/// A summary-only answer refused with a held draft, then resubmitted by summary alone after an
/// edit, appends the patched draft: the streamed prose is the copy that leaves.
#[test]
fn a_summary_only_answer_resubmitting_a_held_draft_shows_once() {
    let mut app = app(40);
    app.reduce_agent(AgentEvent::AgentStart);
    prose_then_answer(
        &mut app,
        answer_call(None),
        StopReason::ToolUse,
        Some(false),
    );
    answer_alone(&mut app, answer_call(None));
    stream(&mut app, BODY);
    assert_eq!(history_rows(&app, "Third."), 1);
}

/// A draft cut off mid-answer was never judged, so a later accepted answer leaves it.
#[test]
fn a_later_answer_leaves_a_cut_off_draft() {
    let mut app = app(40);
    app.reduce_agent(AgentEvent::AgentStart);
    prose_then_answer(&mut app, answer_call(Some(BODY)), StopReason::Length, None);
    answer_alone(&mut app, answer_call(Some("Final reply.")));
    stream(&mut app, "Final reply.");
    assert_eq!(history_rows(&app, "Third."), 1);
    assert_eq!(history_rows(&app, "Final reply."), 1);
}

/// A one-to-three-row screen, and one zero columns wide, under a failed 40-line card and a live
/// thought: nothing panics, and the live area never outgrows the screen it is laid out for.
#[test]
fn a_tiny_screen_keeps_its_live_area_inside_its_rows() -> TestResult {
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    let result: Vec<String> = (1..=40).map(|n| format!("row {n}")).collect();
    let thought = "Step: weigh the next part of the plan.\n\n".repeat(30);
    for (rows, width) in [(1, 80), (2, 80), (3, 80), (1, 0), (3, 0)] {
        let mut app = app(usize::from(rows));
        app.set_width(usize::from(width));
        app.reduce_agent(AgentEvent::AgentStart);
        app.reduce_agent(AgentEvent::ToolExecutionStart {
            tool_call_id: "b0".to_owned(),
            tool_name: "bash".to_owned(),
            args: json!({ "command": "seq 40" }),
        });
        common::tool_ended(
            &mut app,
            ("b0", "bash"),
            &result.join("\n"),
            true,
            json!({ "exitCode": 1 }),
        );
        app.reduce_agent(AgentEvent::MessageUpdate {
            assistant_message_event: AssistantMessageEvent::Start {
                partial: assistant(vec![thinking(&thought)], StopReason::Stop),
            },
        });
        let committed = flat(&app.take_commits());
        let layout = yi_tui::render::layout_chat(&mut app, None, None, rows);
        let live = layout.rows().saturating_sub(layout.floor);
        assert!(live <= rows, "{live} live rows on a {rows}x{width} screen");
        let area = Rect::new(0, 0, width, rows);
        yi_tui::render::paint_chat(&app, &layout, &mut Buffer::empty(area), area);
        assert!(
            width == 0 || committed.iter().any(|row| row.contains("more lines")),
            "a {rows}x{width} screen cut no card: {committed:#?}"
        );
    }
    Ok(())
}
