use std::error::Error;

use yi_runtime::quota::{Group, Quota, Window};
use yi_runtime::quota_view::Section;
use yi_tui::colors::{ColorTier, Theme};
use yi_tui::keymap::{KeyCodeValue, SingleKey};
use yi_tui::popup::{BottomView, PopupResult};
use yi_tui::quota::{QuotaPage, segment};
use yi_tui::status::StatusInput;

use crate::common::flat;

type TestResult = Result<(), Box<dyn Error>>;

fn theme() -> Theme {
    Theme::new(ColorTier::TrueColor, true)
}

fn key(code: KeyCodeValue) -> SingleKey {
    SingleKey {
        code,
        ctrl: false,
        alt: false,
        shift: false,
    }
}

fn window(label: &str, short: &str, used: f64) -> Window {
    Window {
        label: label.to_owned(),
        short: short.to_owned(),
        used,
        reset: Some("2099-01-01T00:00:00Z".to_owned()),
    }
}

fn antigravity() -> Quota {
    Quota {
        provider: "antigravity".to_owned(),
        plan: Some("Google AI Pro (g1-pro-tier)".to_owned()),
        project: Some("aicode-consumers".to_owned()),
        groups: vec![
            Group {
                name: "Gemini Models".to_owned(),
                models: Some("Gemini 4 Neon, Gemini 4 Carbon, Gemini 3.8 Flash".to_owned()),
                windows: vec![window("5-hour", "5h", 0.056), window("weekly", "wk", 0.02)],
            },
            Group {
                name: "Claude and GPT models".to_owned(),
                models: Some("Claude Opus 5.5, GPT-OSS 120B".to_owned()),
                windows: vec![window("5-hour", "5h", 0.0)],
            },
        ],
        note: Some("Models in a group share a weekly limit and a 5-hour limit.".to_owned()),
    }
}

fn page_text(sections: Vec<Section>, width: usize) -> String {
    let page = QuotaPage::ready("antigravity", "", sections);
    flat(&page.lines(width, &theme())).join("\n")
}

#[test]
fn the_page_shows_each_window_with_its_bar_percent_and_reset() {
    let text = page_text(vec![("antigravity".to_owned(), Ok(antigravity()))], 110);
    assert!(
        text.contains("antigravity · Google AI Pro (g1-pro-tier) · aicode-consumers"),
        "{text}"
    );
    assert!(text.contains("Gemini Models"), "{text}");
    assert!(text.contains("Gemini 4 Neon, Gemini 4 Carbon"), "{text}");
    let five_hour = text
        .lines()
        .find(|row| row.contains("5-hour") && row.contains("6% used"))
        .unwrap_or_default();
    assert!(five_hour.contains("█"), "{five_hour}");
    assert!(five_hour.contains("resets in "), "{five_hour}");
    assert!(text.contains("2% used"), "{text}");
    assert!(text.contains("0% used"), "{text}");
    assert!(text.contains("share a weekly limit"), "{text}");
    assert!(text.contains("esc close"), "{text}");
}

#[test]
fn a_narrow_page_moves_the_reset_to_its_own_row_and_cuts_nothing_else() {
    let text = page_text(vec![("antigravity".to_owned(), Ok(antigravity()))], 52);
    let rows: Vec<&str> = text.lines().collect();
    let at = rows
        .iter()
        .position(|row| row.contains("6% used"))
        .unwrap_or(usize::MAX);
    assert!(!rows[at].contains("resets"), "{}", rows[at]);
    assert!(
        rows[at + 1].trim_start().starts_with("resets in "),
        "{}",
        rows[at + 1]
    );
    assert!(rows.iter().all(|row| row.chars().count() <= 52), "{text}");
}

#[test]
fn a_provider_that_fails_is_its_own_error_row_and_the_others_still_draw() {
    let text = page_text(
        vec![
            (
                "anthropic".to_owned(),
                Err("anthropic: quota belongs to a Claude subscription".to_owned()),
            ),
            ("antigravity".to_owned(), Ok(antigravity())),
        ],
        110,
    );
    assert!(
        text.contains("✕ anthropic: quota belongs to a Claude subscription"),
        "{text}"
    );
    assert!(text.contains("Gemini Models"), "{text}");
}

#[test]
fn a_started_window_that_rounds_to_nothing_reads_under_one_percent() {
    let mut quota = antigravity();
    quota.groups[0].windows[0].used = 0.003;
    let text = page_text(vec![("antigravity".to_owned(), Ok(quota))], 110);
    assert!(text.contains("<1% used"), "{text}");
}

#[test]
fn escape_closes_the_page_and_r_is_ignored_while_nothing_is_wanted() {
    let mut page = QuotaPage::ready("antigravity", "", Vec::new());
    assert!(matches!(
        page.handle_key(&key(KeyCodeValue::Esc)),
        PopupResult::Close
    ));
    assert!(matches!(
        page.handle_key(&key(KeyCodeValue::Char('x'))),
        PopupResult::Open
    ));
}

#[test]
fn a_provider_with_no_quota_source_opens_a_page_that_says_where_to_look() {
    let page = QuotaPage::open("openrouter", "");
    let text = flat(&page.lines(110, &theme())).join("\n");
    assert!(
        text.contains("openrouter has no subscription quota"),
        "{text}"
    );
    assert!(text.contains("anthropic, antigravity, kimi"), "{text}");
    assert!(!page.is_busy());
}

#[test]
fn the_status_segment_is_the_window_that_stops_the_model_first() -> TestResult {
    let quota = antigravity();
    let (text, used) = segment(&quota, "Gemini 4 Neon (High)").ok_or("no segment")?;
    assert_eq!(text, "5h 6%");
    assert!((used - 0.056).abs() < 1e-9);
    let (claude, _) = segment(&quota, "Claude Opus 5.5 (High)").ok_or("no segment")?;
    assert_eq!(claude, "5h 0%");
    Ok(())
}

fn status(width: usize, quota: Option<(String, f64)>, cost: Option<&str>) -> String {
    let input = StatusInput {
        model: "gemini-4-neon-high".to_owned(),
        cwd: "/work/project".to_owned(),
        cost: cost.map(str::to_owned),
        quota,
        context_used: 50_000,
        context_window: 1_000_000,
        ..StatusInput::default()
    };
    flat(&[yi_tui::status::render(&input, width, &theme())]).join("")
}

#[test]
fn the_status_row_shows_the_quota_where_the_cost_was() {
    let row = status(120, Some(("5h 6%".to_owned(), 0.056)), None);
    assert!(row.contains("5h 6%"), "{row}");
    assert!(!row.contains('$'), "{row}");
    let spend = status(120, None, Some("$1.23"));
    assert!(spend.contains("$1.23"), "{spend}");
}

#[test]
fn a_narrow_row_drops_the_quota_before_the_model() {
    let row = status(34, Some(("5h 6%".to_owned(), 0.056)), None);
    assert!(row.contains("gemini-4-neon-high"), "{row}");
    assert!(!row.contains("5h 6%"), "{row}");
}

#[test]
fn a_cut_models_line_with_wide_characters_still_fits_its_cells() {
    let mut quota = antigravity();
    quota.groups[0].models = Some("\u{6A21}\u{578B}".repeat(12));
    let page = QuotaPage::ready(
        "antigravity",
        "",
        vec![("antigravity".to_owned(), Ok(quota))],
    );
    let rows = flat(&page.lines(44, &theme()));
    let widest = rows
        .iter()
        .map(|row| unicode_width::UnicodeWidthStr::width(row.as_str()))
        .max()
        .unwrap_or(0);
    assert!(widest <= 44, "{rows:?}");
}
