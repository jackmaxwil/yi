//! The terminal's Search pane over a host whose every answer the test gives, when it gives it.

use yi_runtime::find::search;
use yi_types::edits::EditsParams;
use yi_types::search::{RESTARTING, SearchParams};

use super::*;

impl Desk {
    /// The console with its Search pane open beside the file and `words` searched for.
    fn searching(text: impl AsRef<[u8]>, words: &str) -> Result<Self, Box<dyn Error>> {
        let mut desk = Self::open(text)?;
        desk.found = Some(VecDeque::new());
        desk.play(&format!("key alt-f\ntype {words}"))?;
        desk.rest()?;
        Ok(desk)
    }

    /// The next `_yi/search` or `_yi/edits` the console sent.
    fn asked(&mut self, method: &str) -> Result<Value, Box<dyn Error>> {
        let ask = self.found.as_mut().and_then(VecDeque::pop_front);
        let ask = ask.ok_or_else(|| format!("no {method} was sent"))?;
        assert_eq!(ask["method"], method, "{ask}");
        Ok(ask)
    }

    /// Answers every search asked, page by page, and draws what the console then asks.
    fn find(&mut self) -> TestResult {
        while let Ok(ask) = self.asked("_yi/search") {
            let asked: SearchParams = serde_json::from_value(ask["params"].clone())?;
            let (home, root) = (self.dir.join("home"), self.root());
            let page = search(&home, &root, &asked.query, asked.after, &|| false)?;
            self.reply(&ask, json!({"result": page}));
            self.rest()?;
        }
        Ok(())
    }

    fn edit(&mut self, ask: &Value) -> TestResult {
        let asked: EditsParams = serde_json::from_value(ask["params"].clone())?;
        let (home, root) = (self.dir.join("home"), self.root());
        let made = yi_runtime::draft::edits::answer(&home, &root, &asked.files, &asked.ask)?;
        self.reply(ask, json!({"result": made}));
        Ok(())
    }

    fn busy(&mut self, ask: &Value) {
        let error = json!({"code": -32000, "message": "the worker is being replaced"});
        self.reply(ask, json!({"error": error}));
    }

    fn pane(&mut self) -> Result<Vec<String>, Box<dyn Error>> {
        let mut panes = self.app.state.panes.values();
        let room = panes.find_map(|pane| match &pane.content {
            PaneContent::Editor(tabs) => Some(tabs.room),
            _ => None,
        });
        let mut area = room.ok_or("no editor beside the search")?;
        (area.width, area.height) = (200, 40);
        let theme = self.app.theme;
        focused_rows(yi_console::render::compute_view(
            &mut self.app,
            area,
            &theme,
        ))
    }

    fn row(&mut self, words: &str) -> Result<String, Box<dyn Error>> {
        let rows = self.pane()?;
        let row = rows.iter().find(|row| row.contains(words));
        Ok(row
            .ok_or_else(|| format!("{words:?} in\n{}", rows.join("\n")))?
            .clone())
    }
}

/// Dies with the pane idle while a long replace runs, the way back known only to the list's keys,
/// or a letter held with Ctrl taken for the list's.
#[test]
fn a_replace_is_waited_for_and_its_undo_is_shown_wherever_the_keys_are() -> TestResult {
    let mut desk = Desk::searching("LIMIT é\nLIMIT\n", "LIMIT")?;
    desk.play("key tab\ntype CAP")?;
    desk.rest()?;
    desk.find()?;
    desk.play("key down\nkey ctrl-r\nkey alt-r\nkey ctrl-c\nkey alt-u")?;
    desk.rest()?;
    assert!(desk.asked("_yi/edits").is_err(), "a letter with Ctrl held");
    desk.play("key r")?;
    desk.rest()?;
    let change = desk.asked("_yi/edits")?;
    assert_eq!(desk.row("Replacing…")?, "Replacing…");
    desk.edit(&change)?;
    desk.rest()?;
    desk.find()?;
    assert_eq!(desk.file()?, "CAP é\nCAP\n");
    assert_eq!(desk.row("Replaced 2")?, "Replaced 2 in 1 file  u undo");
    desk.play("key /")?;
    assert_eq!(desk.row("Replaced 2")?, "Replaced 2 in 1 file  ↓ u undo");
    desk.play("key down\nkey u")?;
    desk.rest()?;
    let change = desk.asked("_yi/edits")?;
    desk.edit(&change)?;
    assert_eq!(desk.file()?, "LIMIT é\nLIMIT\n");
    Ok(())
}

/// Dies with a search given up, or a replace said to have been lost, when a worker is swapped.
#[test]
fn a_worker_being_swapped_is_asked_again() -> TestResult {
    let mut desk = Desk::searching("LIMIT\n", "LIMIT")?;
    let ask = desk.asked("_yi/search")?;
    desk.busy(&ask);
    desk.rest()?;
    assert!(desk.asked("_yi/search").is_err(), "asked again at once");
    let began = Instant::now();
    while desk
        .found
        .as_ref()
        .is_some_and(|found| found.is_empty() && began.elapsed() < Duration::from_secs(20))
    {
        desk.rest()?;
    }
    desk.find()?;
    assert_eq!(desk.row("chosen")?, "1 of 1 chosen · 1 file");
    desk.play("key tab\ntype CAP")?;
    desk.rest()?;
    desk.find()?;
    desk.play("key down\nkey r")?;
    desk.rest()?;
    let change = desk.asked("_yi/edits")?;
    desk.busy(&change);
    assert!(RESTARTING.starts_with(&desk.row("restarting")?));
    Ok(())
}

/// Dies with a file whose lines moved shown as if nothing had, or a cut line not said to be cut.
#[test]
fn a_changed_file_and_a_cut_line_say_so_on_their_rows() -> TestResult {
    let long = format!("{}LIMIT\nLIMIT\n", "日".repeat(500));
    let mut desk = Desk::searching(&long, "LIMIT")?;
    desk.find()?;
    let rows = desk.pane()?;
    let said: Vec<&str> = rows.iter().flat_map(|row| row.split_whitespace()).collect();
    let cut = "[… 65 of 505 characters shown (SEARCH_LINE 400); open the file for the rest]";
    assert!(said.join(" ").contains(cut), "{}", rows.join("\n"));
    desk.play("key down\nkey down\nkey down\nkey space")?;
    assert_eq!(desk.row("chosen")?, "1 of 2 chosen · 1 file");
    std::fs::write(desk.root().join(FILE), format!("\n{long}"))?;
    desk.play("key /\nkey enter")?;
    desk.rest()?;
    desk.find()?;
    let row = desk.row("[ ] limit.rs")?;
    assert!(row.contains("limit.rs  changed · tick again"), "{row}");
    assert_eq!(desk.row("chosen")?, "0 of 2 chosen · 0 files");
    Ok(())
}

/// Dies with the lines a person looks through pushing the files they have open off the watch.
#[test]
fn the_picked_line_is_looked_at_and_not_opened() -> TestResult {
    let mut desk = Desk::searching("é LIMIT\n", "LIMIT")?;
    desk.held = true;
    desk.find()?;
    let asks: Vec<&Value> = desk.asks.iter().map(|ask| &ask["params"]["do"]).collect();
    assert_eq!(asks, ["peek"]);
    desk.held = false;
    desk.rest()?;
    assert_eq!(desk.row("1 é LIMIT")?, "1 é LIMIT");
    Ok(())
}

/// Dies with a found line opened in a file whose timeline shows, and only the timeline seen.
#[test]
fn a_found_line_opens_as_text_over_the_files_timeline() -> TestResult {
    let mut desk = Desk::open("é\nLIMIT\n")?;
    desk.found = Some(VecDeque::new());
    desk.play("key alt-h")?;
    desk.rest()?;
    assert!(desk.pane()?[0].ends_with("timeline"));
    desk.play("key alt-f\ntype LIMIT")?;
    desk.rest()?;
    desk.find()?;
    desk.play("key down\nkey down\nkey enter")?;
    desk.rest()?;
    assert_eq!(desk.pane()?[0], "✎ limit.rs");
    assert_eq!(desk.editor()?.text.cursor().0, 1);
    Ok(())
}

/// Dies with a frame that takes seconds on a line with thousands of matches, as minified code has.
#[test]
fn a_line_of_thousands_of_matches_is_drawn_as_fast_as_one_of_one() -> TestResult {
    let frame = |words: &str| -> Result<Duration, Box<dyn Error>> {
        let mut desk = Desk::searching(format!("{}z", "ab".repeat(1_500)), words)?;
        desk.find()?;
        desk.row("─ limit.rs")?;
        let mut least = Duration::MAX;
        for _ in 0..5 {
            let began = Instant::now();
            desk.pane()?;
            least = least.min(began.elapsed());
        }
        Ok(least)
    };
    // Held to the same line with one match on it, so a busy machine slows both.
    let (one, all) = (frame("z")?, frame("a")?);
    assert!(
        all < one * 4,
        "{all:?} for a frame, and {one:?} with one match"
    );
    Ok(())
}

/// Dies with a replace this person made no step of their undo, another app's one of them, or words
/// of another app's taken back with it.
#[test]
fn a_replace_is_a_step_of_the_undo_in_the_app_that_made_it() -> TestResult {
    let text = "LIMIT 日本\nmid\nLIMIT\n";
    let mut left = Desk::searching(text, "LIMIT")?;
    let mut right = Desk::join(Rc::clone(&left.dir), "two.sock")?;
    right.show(FILE)?;
    right.rest()?;
    left.play("key tab\ntype CAP")?;
    left.rest()?;
    left.find()?;
    let replaced = |left: &mut Desk| -> TestResult {
        left.play("key down\nkey r")?;
        left.rest()?;
        let change = left.asked("_yi/edits")?;
        left.edit(&change)?;
        left.rest()?;
        left.find()
    };
    // As the pane's title is pressed: the keys go to the file.
    let undone = |desk: &mut Desk| -> Result<String, Box<dyn Error>> {
        let panes = &desk.app.state.panes;
        let file = panes
            .iter()
            .find_map(|(id, pane)| matches!(pane.content, PaneContent::Editor(_)).then_some(*id));
        let tab = desk.app.state.tab_mut().ok_or("no tab")?;
        tab.layout.focus_pane(file.ok_or("no file")?);
        desk.play("cmd-u")?;
        desk.rest()?;
        desk.text()
    };
    replaced(&mut left)?;
    right.stir()?;
    assert_eq!(right.text()?, "CAP 日本\nmid\nCAP\n");
    assert_eq!(undone(&mut right)?, "CAP 日本\nmid\nCAP\n");
    assert_eq!(right.says(), "nothing to undo");
    assert_eq!(undone(&mut left)?, text);
    let kept = answer(&left.dir.join("home"), &left.root(), FILE, DraftAsk::Open)?;
    assert_eq!(kept.text.as_deref(), Some(text));
    Ok(())
}
