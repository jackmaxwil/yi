use std::error::Error;

use ratatui::text::Line;
use yi_tui::cell::{Cell, TranscriptMode};
use yi_tui::colors::{ColorTier, Theme};
use yi_tui::markdown::{Block, VISUAL_ROWS, chip_blocks, render, render_answer, run_chip};
use yi_tui::port::Reply;
use yi_types::entry::Entry;

type TestResult = Result<(), Box<dyn Error>>;

fn theme() -> Theme {
    Theme::new(ColorTier::TrueColor, true)
}

fn text(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

/// An answer shaped like the one that asked for this: a fix the reader runs themselves, one long
/// chained command, then fences that are not for a shell and a paragraph spelling the chip.
const REPLY: &str = "Fix (on your side): run this from the main checkout:\n\n\
```bash\ncd ~/Development/yi && git pull --ff-only origin main && scripts/build_dist.sh && \\\n  \
cp target/dist/yi ~/.local/bin/yi && yi --version\n```\n\n\
```rust\nfn main() {}\n```\n\n\
```\nunlabelled\n```\n\n\
```sh title=check\necho hi\n```\n\n\
The button reads ▶ run, and a fence with nothing in it is still a fence:\n\n\
```zsh\n```\n";

/// Dies with a chip on every surface that renders markdown, where a viewer or a solo transcript
/// would draw a button nothing can press, or with a chip on a fence that is not a shell's.
#[test]
fn only_a_surface_that_can_press_it_gets_a_chip_and_only_on_shell_fences() -> TestResult {
    let theme = theme();
    let quiet = render(REPLY, 60, &theme);
    assert!(
        quiet.iter().all(|line| run_chip(line).is_none()),
        "plain rendering drew a chip"
    );
    assert!(
        render_answer(REPLY, 60, &theme)
            .iter()
            .all(|line| run_chip(line).is_none()),
        "an answer drew a chip on a surface that cannot press it"
    );

    let mut pressable = theme;
    pressable.run = true;
    let rows = render_answer(REPLY, 60, &pressable);
    let chipped: Vec<String> = rows
        .iter()
        .filter(|line| run_chip(line).is_some())
        .map(|line| text(line).trim_start_matches("│ ").to_owned())
        .collect();
    assert_eq!(
        chipped,
        ["bash  ▶ run ", "sh title=check  ▶ run ", "zsh  ▶ run "],
        "one chip per shell fence, none on rust, unlabelled or the paragraph"
    );
    assert!(
        rows.iter()
            .any(|line| text(line).contains("The button reads ▶ run")),
        "the paragraph that spells the chip is still drawn"
    );
    Ok(())
}

/// Dies with a chip that points at another fence's command: the console recovers the code by the
/// chip's ordinal, so the ordinals must follow the order the fences are drawn in.
#[test]
fn the_chip_blocks_are_the_fences_in_the_order_their_chips_are_drawn() {
    let shell = |code: &str| Block::Shell(code.to_owned());
    assert_eq!(
        chip_blocks(REPLY),
        [
            shell(
                "cd ~/Development/yi && git pull --ff-only origin main && scripts/build_dist.sh && \\\n  \
                 cp target/dist/yi ~/.local/bin/yi && yi --version\n"
            ),
            shell("echo hi\n"),
            shell(""),
        ]
    );
}

/// Dies with a reply's chart given no chip (nothing to press to see it), its chip counted out of
/// draw order so a press opens a neighbour's page, or a plain code fence chipped.
#[test]
fn an_html_or_svg_fence_gets_a_view_chip_in_draw_order() {
    let reply = "```html\n<b>tide</b>\n```\n\n```rust\nfn main() {}\n```\n\n\
                 ```sh\nls\n```\n\n```svg\n<svg/>\n```\n";
    assert_eq!(
        chip_blocks(reply),
        [
            Block::Visual("text/html", "<b>tide</b>\n".to_owned()),
            Block::Shell("ls\n".to_owned()),
            Block::Visual("image/svg+xml", "<svg/>\n".to_owned()),
        ]
    );
    let mut theme = theme();
    theme.run = true;
    let rows = render_answer(reply, 60, &theme);
    let chipped: Vec<String> = rows
        .iter()
        .filter(|line| run_chip(line).is_some())
        .map(|line| line.spans.iter().map(|s| s.content.as_ref()).collect())
        .collect();
    assert_eq!(chipped.len(), 3, "{chipped:#?}");
    assert!(chipped[0].ends_with("◆ view "), "{chipped:#?}");
    assert!(chipped[1].ends_with("▶ run "), "{chipped:#?}");
}

/// Dies with a chip drawn where its columns are not: the press resolves against the span's
/// start, which the answer's own gutter pushes right.
#[test]
fn the_chip_reports_the_columns_it_is_drawn_in() -> TestResult {
    let mut themed = theme();
    themed.run = true;
    let lines = Cell::Assistant {
        markdown: REPLY.to_owned(),
    }
    .lines(60, &themed, TranscriptMode::Normal, 0, "");
    let row = lines
        .iter()
        .find(|line| run_chip(line).is_some())
        .ok_or("no chip on the assistant cell")?;
    let (from, to) = run_chip(row).ok_or("no chip")?;
    let drawn: String = text(row).chars().skip(from).take(to - from).collect();
    assert_eq!(drawn, " ▶ run ");

    let plain = Cell::Assistant {
        markdown: REPLY.to_owned(),
    }
    .lines(60, &theme(), TranscriptMode::Normal, 0, "");
    assert!(plain.iter().all(|line| run_chip(line).is_none()));
    Ok(())
}

const TWO: &str = "First, update:\n\n```bash\ngit pull first\n```\n\nThen build:\n\n\
```sh\nscripts/build second\n```\n\nThat is all.\n";

/// Dies with a chip that runs its neighbour's command once a scroll clips the cell's first chip
/// off the top: the ordinal counts the chips above the window too, or the second row would
/// answer as the first.
#[test]
fn each_painted_chip_runs_the_fence_it_sits_on_at_every_scroll() -> TestResult {
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    let mut themed = theme();
    themed.run = true;
    let mut app = yi_tui::app::App::new(
        crate::common::options(),
        themed,
        yi_tui::keymap::default_keymap(),
        80,
    );
    app.commit_cell(&Cell::User {
        text: "update".to_owned(),
    });
    app.commit_cell(&Cell::Assistant {
        markdown: TWO.to_owned(),
    });
    for i in 0..12 {
        app.commit_cell(&Cell::Assistant {
            markdown: format!("filler {i}\n"),
        });
    }
    let area = Rect::new(2, 0, 50, 12);
    let mut seen = std::collections::BTreeSet::new();
    for scroll in 0..40 {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 60, 12));
        let mut held = scroll;
        yi_tui::render::paint_pane(&mut app, None, &mut buffer, area, &mut held);
        for (rect, cell, ordinal) in app.run_chips() {
            let code = match app.chip_block(cell, ordinal) {
                Some(Block::Shell(code)) => code,
                _ => String::new(),
            };
            let row: String = (0..60)
                .filter_map(|x| {
                    buffer
                        .cell((x, rect.y))
                        .map(|cell| cell.symbol().to_owned())
                })
                .collect();
            let label = if code.contains("first") { "bash" } else { "sh" };
            assert!(
                row.contains(label) && row.contains("▶ run"),
                "scroll {scroll}: {code:?} runs from {row:?}"
            );
            let chip: String = (rect.x..rect.right())
                .filter_map(|x| {
                    buffer
                        .cell((x, rect.y))
                        .map(|cell| cell.symbol().to_owned())
                })
                .collect();
            assert_eq!(chip, " ▶ run ", "scroll {scroll}: the rect misses the chip");
            seen.insert(code);
        }
    }
    assert_eq!(
        seen.into_iter().collect::<Vec<_>>(),
        ["git pull first\n", "scripts/build second\n"],
        "both chips were reachable by scrolling"
    );
    Ok(())
}

const LONG_HEADER: &str =
    "Install it:\n\n```bash title=\"install the CLI and build the dist binary\"\ngit pull\n```\n";

/// Dies with a chip whose rect runs past its pane, where the buffer clips the chip but a press on
/// the split border or the neighbour still ran the model's command.
#[test]
fn a_chip_past_its_pane_is_clamped_to_it_and_one_entirely_outside_is_not_offered() -> TestResult {
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    let mut themed = theme();
    themed.run = true;
    let mut app = yi_tui::app::App::new(
        crate::common::options(),
        themed,
        yi_tui::keymap::default_keymap(),
        80,
    );
    app.commit_cell(&Cell::Assistant {
        markdown: LONG_HEADER.to_owned(),
    });
    let area = Rect::new(2, 0, 60, 10);
    let paint = |app: &mut yi_tui::app::App, width: u16| {
        let area = Rect { width, ..area };
        let mut buffer = Buffer::empty(Rect::new(0, 0, 80, 12));
        let mut held = 0;
        yi_tui::render::paint_pane(app, None, &mut buffer, area, &mut held);
        area
    };
    let wide = paint(&mut app, area.width);
    let (chip, cell, ordinal) = app.run_chips().first().copied().ok_or("no chip")?;
    assert_eq!(
        app.chip_block(cell, ordinal),
        Some(Block::Shell("git pull\n".to_owned()))
    );
    let start = chip.x.saturating_sub(wide.x);

    let narrow = paint(&mut app, start.saturating_add(4));
    let clipped = app
        .run_chips()
        .first()
        .copied()
        .ok_or("no chip in the narrow pane")?;
    assert_eq!(
        clipped.0.right(),
        narrow.right(),
        "a chip half cut by the pane kept a rect past it: {:?} in {narrow:?}",
        clipped.0
    );

    paint(&mut app, start);
    assert!(
        app.run_chips().is_empty(),
        "a chip wholly past the pane was still offered: {:?}",
        app.run_chips()
    );
    Ok(())
}
#[test]
fn htm_links_get_the_same_page_chip_as_html_links() {
    assert_eq!(
        chip_blocks("![report](out/report.HTM)"),
        [Block::File("out/report.HTM".to_owned())]
    );
}

/// Dies with a linked page or picture given no chip (nothing to press to open it), a GIF or a
/// web address chipped as one, the file's chip counted out of draw order, or no rows kept for it.
#[test]
fn an_image_link_to_a_page_or_picture_gets_a_view_chip_and_its_rows() {
    let reply = "See ![coverage](out/coverage.html) and ![plot](out/plot.png).\n\n\
                 ![remote](https://x.dev/a.html) ![spin](out/a.gif)\n\n```sh\nls\n```\n";
    assert_eq!(
        chip_blocks(reply),
        [
            Block::File("out/coverage.html".to_owned()),
            Block::File("out/plot.png".to_owned()),
            Block::Shell("ls\n".to_owned()),
        ]
    );
    let mut theme = theme();
    theme.run = true;
    let rows = render_answer(reply, 80, &theme);
    let chipped: Vec<usize> = (rows.iter().enumerate())
        .filter_map(|(at, line)| run_chip(line).map(|_| at))
        .collect();
    assert_eq!(chipped.len(), 3);
    let plot = chipped.get(1).copied().unwrap_or_default();
    let kept = (rows.iter().skip(plot + 1).take(VISUAL_ROWS))
        .filter(|line| text(line).trim().is_empty())
        .count();
    assert_eq!(kept, VISUAL_ROWS, "the picture's rows under its chip");
}

/// Dies with a one-line chart fence keeping one row, so the page drawn over it is a sliver.
#[test]
fn a_visual_fence_keeps_its_rows_for_the_page() {
    let mut theme = theme();
    theme.run = true;
    let rows = render_answer("```svg\n<svg/>\n```\n\nafter", 60, &theme);
    let said: Vec<String> = rows
        .iter()
        .map(|line| line.spans.iter().map(|s| s.content.as_ref()).collect())
        .collect();
    let head = said
        .iter()
        .position(|row| row.contains("svg"))
        .unwrap_or(usize::MAX);
    let after = said
        .iter()
        .position(|row| row.contains("after"))
        .unwrap_or(0);
    assert!(
        after > head.saturating_add(yi_tui::markdown::VISUAL_ROWS),
        "{said:#?}"
    );
}

/// The demo reply that showed both pictures blank: a chart, a line of prose, then a live page.
const CHARTS: &str = "Here is a chart:\n\n```svg\n<svg xmlns=\"http://www.w3.org/2000/svg\" \
width=\"600\" height=\"300\"><rect width=\"600\" height=\"300\" fill=\"#fff\"/><g fill=\"#3a8\">\n\
<rect x=\"20\" y=\"200\" width=\"60\" height=\"90\"/><rect x=\"100\" y=\"120\" width=\"60\" \
height=\"170\"/>\n<rect x=\"260\" y=\"60\" width=\"60\" height=\"230\"/></g>\n<text x=\"20\" \
y=\"25\" font-size=\"20\">Test durations</text></svg>\n```\n\nAnd an html one:\n\n```html\n\
<div style=\"font:24px sans-serif;padding:20px;background:#fde\">Hello from <b>Moli</b></div>\n\
<script>document.title = new Date().toISOString()</script>\n```\n";

/// Dies with a picture's rows naming an image nothing is drawn as (a body split across stream
/// commits hashes to another id), or with a picture landing below text that follows its fence.
#[test]
fn a_streamed_reply_commits_each_picture_under_its_own_text_naming_its_whole_body() -> TestResult {
    use yi_types::event::{AgentEvent, AssistantMessageEvent};
    let message = |text: &str| {
        yi_runtime::faux::faux_assistant_message(
            vec![yi_runtime::faux::faux_text(text)],
            yi_types::message::StopReason::Stop,
        )
    };
    let mut themed = theme();
    themed.visuals = true;
    let mut app = yi_tui::app::App::new(
        crate::common::options(),
        themed,
        yi_tui::keymap::default_keymap(),
        80,
    );
    app.set_rows(24);
    app.reduce_agent(AgentEvent::AgentStart);
    app.reduce_agent(AgentEvent::MessageStart {
        message: message(""),
    });
    let mut rows: Vec<Line<'static>> = Vec::new();
    let chars: Vec<char> = CHARTS.chars().collect();
    for delta in chars.chunks(7) {
        app.reduce_agent(AgentEvent::MessageUpdate {
            assistant_message_event: AssistantMessageEvent::TextDelta {
                content_index: 0,
                delta: delta.iter().collect(),
            },
        });
        rows.extend(app.take_commits());
    }
    app.reduce_agent(AgentEvent::MessageEnd {
        message: message(CHARTS),
    });
    rows.extend(app.take_commits());

    let image = |line: &Line<'_>| {
        line.spans.iter().find_map(|span| match span.style.fg {
            Some(ratatui::style::Color::Rgb(r, g, b)) if span.content.contains('\u{10EEEE}') => {
                Some(u32::from_be_bytes([0, r, g, b]))
            }
            _ => None,
        })
    };
    let mut drawn: Vec<(usize, u32)> = Vec::new();
    for (at, line) in rows.iter().enumerate() {
        if let Some(id) = image(line)
            && drawn.last().is_none_or(|(_, last)| *last != id)
        {
            drawn.push((at, id));
        }
    }
    let wanted: Vec<u32> = chip_blocks(CHARTS)
        .into_iter()
        .filter_map(|block| match block {
            Block::Visual(_, body) => Some(yi_tui::visual::id_for(&body)),
            Block::Shell(_) | Block::File(_) | Block::Picture(..) => None,
        })
        .collect();
    let ids: Vec<u32> = drawn.iter().map(|(_, id)| *id).collect();
    assert_eq!(ids, wanted, "the pictures' rows name other images");
    let said: Vec<String> = rows.iter().map(text).collect();
    let between = said
        .iter()
        .position(|row| row.contains("And an html one"))
        .ok_or("the prose between the pictures never committed")?;
    let (first, second) = (drawn.first().map(|d| d.0), drawn.get(1).map(|d| d.0));
    assert!(
        first < Some(between) && Some(between) < second,
        "pictures at {first:?} and {second:?}, the prose between them at {between}"
    );
    assert!(
        said.iter()
            .all(|row| !row.contains("<svg") && !row.contains("<div")),
        "a picture's raw code reached scrollback"
    );
    Ok(())
}

/// Dies with a chart's source lost or a chart left as code: a fence too large to draw stays its
/// code with pictures on, and every drawable fence, five in one reply too, shows no code at all.
#[test]
fn a_fence_that_gets_no_picture_keeps_its_code() {
    let mut themed = theme();
    themed.visuals = true;
    let huge = format!("```svg\n<svg>{}</svg>\n```\n", "x".repeat(20_000));
    let said: Vec<String> = render_answer(&huge, 80, &themed).iter().map(text).collect();
    assert!(
        said.iter().any(|row| row.contains("<svg>")),
        "{:.200?}",
        said
    );
    let five = "```svg\n<svg id=n/>\n```\n\n".repeat(5);
    let said: Vec<String> = render_answer(&five, 80, &themed).iter().map(text).collect();
    let headers = said
        .iter()
        .filter(|row| row.contains("◆ svg visual"))
        .count();
    let code = said
        .iter()
        .filter(|row| row.contains("<svg id=n/>"))
        .count();
    assert_eq!((headers, code), (5, 0), "{said:#?}");
}

/// The recorded session whose one message read a text file and then a 64×64 PNG, its picture's
/// type and body set to `picture`; the scrubber masks an image body as a secret, so the
/// recording carries the PNG it read back.
fn read_a_picture(picture: Option<(&str, &str)>) -> Result<Vec<Entry>, Box<dyn Error>> {
    let recorded = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/sessions/01a24cbc.jsonl"
    );
    let mut entries = Vec::new();
    for line in std::fs::read_to_string(recorded)?.lines() {
        let mut value: serde_json::Value = serde_json::from_str(line)?;
        if let Some((mime, data)) = picture
            && let Some(blocks) = value["message"]["content"].as_array_mut()
        {
            for block in blocks.iter_mut().filter(|block| block["type"] == "image") {
                block["mimeType"] = mime.into();
                block["data"] = data.into();
            }
        }
        if let Ok(entry) = serde_json::from_value(value) {
            entries.push(entry);
        }
    }
    Ok(entries)
}

fn painted(app: &mut yi_tui::app::App) -> Vec<String> {
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    let mut buffer = Buffer::empty(Rect::new(0, 0, 80, 40));
    yi_tui::render::paint_pane(app, None, &mut buffer, Rect::new(2, 0, 70, 40), &mut 0);
    (0..40)
        .map(|y| {
            (0..80)
                .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
                .collect()
        })
        .collect()
}

/// Dies with a tool's picture the user never sees: the card of a `read` that returned a PNG
/// ends in a picture row with a view chip over the rows a pane draws it in, even after a read
/// that folds, the chip names that picture, and a body that is not an image's base64 draws no
/// chip a page would take as written.
#[test]
fn a_tool_results_picture_ends_its_card_in_a_view_chip_and_its_rows() -> TestResult {
    let png = yi_types::encoding::base64(&std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../runtime/tests/fixtures/documents/checker.png"
    ))?);
    let mut themed = theme();
    themed.run = true;
    let opened = |picture| -> Result<yi_tui::app::App, Box<dyn Error>> {
        let keymap = yi_tui::keymap::default_keymap();
        let mut app = yi_tui::app::App::new(crate::common::options(), themed, keymap, 80);
        app.apply(Reply::History(read_a_picture(picture)?));
        Ok(app)
    };
    let mut app = opened(None)?;
    let rows = painted(&mut app);
    let chips = app.run_chips();
    let [(rect, cell, ordinal)] = chips.as_slice() else {
        return Err(format!("one chip, got {chips:?} over {rows:#?}").into());
    };
    let head = rows.get(usize::from(rect.y)).ok_or("chip row")?;
    assert!(
        head.contains("│ picture 64×64  ◆ view"),
        "the picture row: {head:?}"
    );
    let under = rows.iter().skip(usize::from(rect.y) + 1).take(VISUAL_ROWS);
    assert!(
        under.clone().count() == VISUAL_ROWS && under.clone().all(|row| row.trim() == "│"),
        "the rows kept for it: {rows:#?}"
    );
    assert_eq!(
        app.chip_block(*cell, *ordinal),
        Some(Block::Picture("image/png".to_owned(), png.clone()))
    );
    let (_, body) = app.chip_picture(*cell, *ordinal).ok_or("picture missing")?;
    let (_, again) = app.chip_picture(*cell, *ordinal).ok_or("picture missing")?;
    assert!(std::ptr::eq(body.as_ptr(), again.as_ptr()));
    assert!(
        rows.iter()
            .any(|row| row.contains("It is a 64 by 64 checkerboard."))
    );

    for picture in [("image/png", "[MASKED]"), ("text/html", png.as_str())] {
        let mut app = opened(Some(picture))?;
        let rows = painted(&mut app);
        assert!(app.run_chips().is_empty(), "{:?} drew a chip", picture.0);
        assert!(rows.iter().all(|row| !row.contains("picture")), "{rows:#?}");
    }
    Ok(())
}
/// Dies with the white page back or the image never sent: on a kitty terminal a tool picture
/// draws placeholder cells naming one image id, and the bytes written are that picture's own
/// PNG under the same id, so a transparent pixel shows the terminal's ground.
#[test]
fn a_kitty_picture_draws_placeholders_and_sends_its_png() -> TestResult {
    let png = yi_types::encoding::base64(&std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../runtime/tests/fixtures/documents/checker.png"
    ))?);
    let mut themed = theme();
    themed.run = true;
    let keymap = yi_tui::keymap::default_keymap();
    let mut app = yi_tui::app::App::new(crate::common::options(), themed, keymap, 80);
    app.set_kitty(true);
    app.apply(Reply::History(read_a_picture(None)?));
    let rows = painted(&mut app);
    let id = yi_tui::visual::id_for(&png);
    let at = rows
        .iter()
        .position(|row| row.contains("picture 64×64"))
        .ok_or("no picture row")?;
    assert!(
        rows.iter()
            .skip(at + 1)
            .take(4)
            .any(|row| row.contains('\u{10EEEE}')),
        "the picture's rows: {rows:#?}"
    );
    let mut out = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while out.is_empty() && std::time::Instant::now() < deadline {
        yi_tui::picture::tick(&mut app, &mut out);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let said = String::from_utf8_lossy(&out);
    assert!(said.contains(&format!("f=100,a=t,i={id},")), "{said:.120}");
    assert!(said.contains(&format!("a=p,U=1,i={id},c=")), "{said:.120}");
    Ok(())
}
