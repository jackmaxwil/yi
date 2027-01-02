use crate::common;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

use serde_json::json;
use yi_tui::app::{App, TuiOptions};
use yi_tui::colors::{ColorTier, Theme};
use yi_tui::input::handle_terminal_event;
use yi_tui::keymap::{KeyCodeValue, SingleKey, default_keymap};
use yi_tui::model::{ModelPopup, advanced_hint, cycle_efforts, step_effort};
use yi_tui::popup::{BottomMouse, BottomView, PopupResult};
use yi_types::model::{Effort, Model};

fn reasoning(id: &str, map: Option<serde_json::Value>) -> Model {
    let mut model = common::test_model(id);
    model.reasoning = true;
    model.thinking_level_map = map;
    model
}

fn key(code: KeyCodeValue) -> SingleKey {
    SingleKey {
        code,
        ctrl: false,
        alt: false,
        shift: false,
    }
}

fn text(popup: &ModelPopup) -> String {
    let theme = Theme::new(ColorTier::TrueColor, true);
    crate::common::flat(&popup.lines(80, &theme)).join("\n")
}

#[test]
fn the_cycle_never_walks_into_the_advanced_tiers() {
    let model = reasoning("m", Some(json!({"xhigh": "xhigh", "max": "max"})));
    assert!(model.supported_efforts().contains(&Effort::Max));
    assert!(
        !cycle_efforts(&model)
            .iter()
            .any(|effort| effort.is_advanced())
    );
    assert_eq!(step_effort(&model, Effort::High, true), None);
}

#[test]
fn a_bounded_raise_names_where_the_advanced_tiers_live() {
    let model = reasoning("m", Some(json!({"xhigh": "xhigh", "max": "max"})));
    let hint = advanced_hint(&model).unwrap_or_default();
    assert!(hint.contains("xhigh"), "{hint}");
    assert!(hint.contains("max"), "{hint}");
    assert!(hint.contains("More reasoning"), "{hint}");
}

#[test]
fn a_model_without_advanced_tiers_offers_no_hint() {
    assert_eq!(advanced_hint(&reasoning("m", None)), None);
}

#[test]
fn stepping_walks_the_advertised_ladder_in_both_directions() {
    let model = reasoning("m", None);
    assert_eq!(
        step_effort(&model, Effort::Medium, true),
        Some(Effort::High)
    );
    assert_eq!(
        step_effort(&model, Effort::Medium, false),
        Some(Effort::Low)
    );
    assert_eq!(step_effort(&model, Effort::Off, false), None);
}

#[test]
fn an_unadvertised_current_anchors_instead_of_guessing() {
    let model = reasoning(
        "m",
        Some(json!({"minimal": null, "low": null, "medium": null})),
    );
    assert_eq!(cycle_efforts(&model), vec![Effort::Off, Effort::High]);
    assert_eq!(step_effort(&model, Effort::Low, true), None);
    assert_eq!(step_effort(&model, Effort::Low, false), Some(Effort::Off));
}

#[test]
fn picking_a_model_opens_its_effort_list() {
    let model = reasoning("m", None);
    let mut popup = ModelPopup::new(vec![model.clone()], &model, Effort::Medium, &[], false);
    assert!(text(&popup).contains("faux/m"));
    assert!(matches!(
        popup.handle_key(&key(KeyCodeValue::Enter)),
        PopupResult::Open
    ));
    let shown = text(&popup);
    assert!(shown.contains("reasoning for faux/m"), "{shown}");
    assert!(shown.contains("medium"), "{shown}");
    assert!(!shown.contains("More reasoning"), "{shown}");
}

#[test]
fn the_advanced_tiers_need_the_second_step() {
    let model = reasoning("m", Some(json!({"xhigh": "xhigh", "max": "max"})));
    let mut popup = ModelPopup::new(vec![model.clone()], &model, Effort::Medium, &[], false);
    popup.handle_key(&key(KeyCodeValue::Enter));
    let shown = text(&popup);
    assert!(shown.contains("More reasoning"), "{shown}");
    assert!(!shown.contains("xhigh"), "{shown}");

    for _ in 0..8 {
        popup.handle_key(&key(KeyCodeValue::Down));
    }
    popup.handle_key(&key(KeyCodeValue::Enter));
    let shown = text(&popup);
    assert!(shown.contains("xhigh"), "{shown}");
    assert!(shown.contains("max"), "{shown}");

    popup.handle_key(&key(KeyCodeValue::Enter));
    assert_eq!(
        popup.chosen.map(|(_, effort)| effort),
        Some(Effort::XHigh),
        "the first advanced row is the weaker tier"
    );
}

#[test]
fn a_single_rung_model_skips_the_effort_step() {
    let model = common::test_model("plain");
    let mut popup = ModelPopup::new(vec![model.clone()], &model, Effort::Medium, &[], false);
    assert!(matches!(
        popup.handle_key(&key(KeyCodeValue::Enter)),
        PopupResult::Close
    ));
    assert_eq!(popup.chosen.map(|(_, effort)| effort), Some(Effort::Off));
}

#[test]
fn typing_filters_and_the_current_model_is_marked() {
    let a = reasoning("alpha", None);
    let b = reasoning("beta", None);
    let mut popup = ModelPopup::new(vec![a.clone(), b], &a, Effort::Medium, &[], false);
    assert!(text(&popup).contains("› faux/alpha"));
    popup.handle_key(&key(KeyCodeValue::Char('b')));
    let shown = text(&popup);
    assert!(shown.contains("faux/beta"), "{shown}");
    assert!(!shown.contains("faux/alpha"), "{shown}");
}

fn routed(lab: &str, id: &str) -> Model {
    let mut model = common::test_model(&format!("{lab}/{id}"));
    model.provider = "openrouter".to_owned();
    model
}

/// Without kitty the slot carries the lab's glyph; with it, two blank cells the image covers.
#[test]
fn the_slot_reads_the_glyph_where_no_image_can_be_drawn() {
    let models = vec![
        routed("openai", "gpt-6-astra"),
        routed("z-ai", "glm-5"),
        common::test_model("faux-1"),
    ];
    let current = common::test_model("faux-1");
    let plain = ModelPopup::new(models.clone(), &current, Effort::Medium, &[], false);
    let shown = text(&plain);
    assert!(
        shown.contains(" OP   openrouter/openai/gpt-6-astra"),
        "{shown}"
    );
    assert!(shown.contains(" ZA   openrouter/z-ai/glm-5"), "{shown}");
    assert!(shown.contains(" FA › faux/faux-1"), "{shown}");
    let kitty = ModelPopup::new(models, &current, Effort::Medium, &[], true);
    let shown = text(&kitty);
    assert!(
        shown.contains("     openrouter/openai/gpt-6-astra"),
        "{shown}"
    );
    assert!(
        shown.contains(" ZA   openrouter/z-ai/glm-5"),
        "a placeholder lab keeps its glyph: {shown}"
    );
    assert_eq!(kitty.visible_keys(), vec!["faux", "openai", "z-ai"]);
}

fn ctrl(code: KeyCodeValue) -> SingleKey {
    SingleKey {
        ctrl: true,
        ..key(code)
    }
}

/// Dies with ctrl+c typed as a literal `c` into the filter and the picker left open: other ctrl
/// keys must not be typed, and the key that means "stop" must close the picker.
#[test]
fn ctrl_c_closes_the_model_picker_and_other_ctrl_keys_are_not_typed() {
    let model = reasoning("m", None);
    let mut popup = ModelPopup::new(vec![model.clone()], &model, Effort::Medium, &[], false);
    assert!(matches!(
        popup.handle_key(&ctrl(KeyCodeValue::Char('x'))),
        PopupResult::Open
    ));
    assert!(!text(&popup).contains("model x"), "{}", text(&popup));

    let mut app = App::new(
        TuiOptions {
            model: model.clone(),
            session_name: "model-picker".to_owned(),
            ..common::options()
        },
        Theme::new(ColorTier::TrueColor, true),
        default_keymap(),
        80,
    );
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    handle_terminal_event(
        &mut app,
        &tx,
        Event::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT)),
    );
    assert!(app.bottom_open(), "alt-m opened no picker");
    handle_terminal_event(
        &mut app,
        &tx,
        Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
    );
    assert!(!app.bottom_open(), "the picker stays after ctrl-c");
}

fn install_keyed_and_unkeyed_providers() -> Result<(), Box<dyn std::error::Error>> {
    let models: Vec<serde_json::Value> = std::iter::once(json!({
        "id": "present", "contextWindow": 1, "maxTokens": 1
    }))
    .chain((1..15).map(|index| {
        json!({
            "id": format!("m-{index:02}"), "contextWindow": 1, "maxTokens": 1
        })
    }))
    .collect();
    let providers: yi_types::config::Providers = serde_json::from_value(json!({
        "keyed": {
            "baseUrl": "https://keyed.invalid/v1",
            "apiKey": "test-key",
            "models": models
        },
        "unkeyed": {
            "baseUrl": "https://unkeyed.invalid/v1",
            "models": [{"id": "hidden", "contextWindow": 1, "maxTokens": 1}]
        }
    }))?;
    yi_runtime::set_custom_providers(&providers);
    Ok(())
}

#[test]
fn model_picker_hides_uncredentialed_providers() -> Result<(), Box<dyn std::error::Error>> {
    if common::isolated("model_picker::model_picker_hides_uncredentialed_providers")? {
        return Ok(());
    }
    install_keyed_and_unkeyed_providers()?;
    assert!(
        yi_runtime::available_models()
            .iter()
            .any(|model| { model.provider == "unkeyed" && model.id == "hidden" })
    );
    let current = yi_runtime::resolve_model("keyed", "present")
        .ok_or_else(|| std::io::Error::other("keyed model is absent"))?;
    let mut app = App::new(
        TuiOptions {
            model: current,
            session_name: "credential-picker".to_owned(),
            ..common::options()
        },
        Theme::new(ColorTier::TrueColor, true),
        default_keymap(),
        80,
    );
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    for character in "/model".chars() {
        handle_terminal_event(
            &mut app,
            &tx,
            Event::Key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE)),
        );
    }
    handle_terminal_event(
        &mut app,
        &tx,
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    let shown = common::live_rows(&mut app)?.join("\n");
    assert!(shown.contains("keyed/present"), "{shown}");
    for character in "unkeyed".chars() {
        handle_terminal_event(
            &mut app,
            &tx,
            Event::Key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE)),
        );
    }
    let shown = common::live_rows(&mut app)?.join("\n");
    assert!(!shown.contains("unkeyed/hidden"), "{shown}");
    Ok(())
}

/// The picker opens on cached models; a provider that never answers must not hold the input
/// thread, and its list lands in the same filtered picker when it arrives.
#[test]
fn a_slow_provider_does_not_hold_the_picker_open() -> Result<(), Box<dyn std::error::Error>> {
    if common::isolated("model_picker::a_slow_provider_does_not_hold_the_picker_open")? {
        return Ok(());
    }
    use std::io::{Read, Write};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let release = Arc::new(AtomicBool::new(false));
    let server_release = Arc::clone(&release);
    crate::threads::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut request = Vec::new();
        let mut byte = [0_u8; 1];
        while request.windows(4).last() != Some(b"\r\n\r\n") && request.len() < 4096 {
            if stream.read(&mut byte).ok() != Some(1) {
                break;
            }
            request.push(byte[0]);
        }
        while !server_release.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let body = r#"{"data":[{"id":"discovered"}]}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes());
    });
    let watchdog_release = Arc::clone(&release);
    crate::threads::spawn(move || {
        std::thread::sleep(Duration::from_secs(2));
        watchdog_release.store(true, Ordering::SeqCst);
    });
    let providers: yi_types::config::Providers = serde_json::from_value(json!({
        "slowgw": {
            "baseUrl": format!("http://127.0.0.1:{port}/v1"),
            "apiKey": "test-key",
            "models": []
        }
    }))?;
    yi_runtime::set_custom_providers(&providers);
    let mut app = App::new(
        TuiOptions {
            session_name: "slow-discovery".to_owned(),
            ..common::options()
        },
        Theme::new(ColorTier::TrueColor, true),
        default_keymap(),
        80,
    );
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let (ui_tx, ui_rx) = std::sync::mpsc::channel();
    drop(ui_tx);
    let mut port = common::ListPort::default();
    let started = Instant::now();
    press(&mut app, &tx, "/model");
    let opened_in = started.elapsed();
    assert!(app.bottom_open(), "the picker did not open");
    assert!(
        opened_in < Duration::from_secs(1),
        "the picker waited {opened_in:?} for model discovery"
    );
    for character in "discovered".chars() {
        handle_terminal_event(
            &mut app,
            &tx,
            Event::Key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE)),
        );
    }
    release.store(true, Ordering::SeqCst);
    let mut shown = String::new();
    for _ in 0..200 {
        yi_tui::tick(&mut app, &mut port, &ui_rx, &tx);
        shown = common::live_rows(&mut app)?.join("\n");
        if shown.contains("slowgw/discovered") {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(shown.contains("model discovered"), "{shown}");
    assert!(shown.contains("slowgw/discovered"), "{shown}");
    Ok(())
}

#[test]
fn fuzzy_multi_token_search_and_display_name_matching() {
    let mut sonnet = routed("anthropic", "claude-sonnet-4");
    sonnet.name = "Claude Sonnet 4".to_owned();
    let mut flash = routed("google", "gemini-2.5-flash");
    flash.name = "Fast Gemini".to_owned();
    let current = sonnet.clone();
    let mut popup = ModelPopup::new(vec![flash, sonnet], &current, Effort::Medium, &[], false);
    for ch in "or son".chars() {
        let code = if ch == ' ' {
            KeyCodeValue::Space
        } else {
            KeyCodeValue::Char(ch)
        };
        popup.handle_key(&key(code));
    }
    let shown = text(&popup);
    assert!(
        shown.contains("openrouter/anthropic/claude-sonnet-4"),
        "{shown}"
    );
    assert!(!shown.contains("gemini-2.5-flash"), "{shown}");
    assert!(shown.contains("1/2"), "{shown}");

    popup.handle_key(&ctrl(KeyCodeValue::Char('u')));
    for ch in "fast gem".chars() {
        let code = if ch == ' ' {
            KeyCodeValue::Space
        } else {
            KeyCodeValue::Char(ch)
        };
        popup.handle_key(&key(code));
    }
    let shown = text(&popup);
    assert!(shown.contains("gemini-2.5-flash"), "{shown}");
    assert!(!shown.contains("claude-sonnet-4"), "{shown}");
}

#[test]
fn paging_ctrl_nav_and_loud_scroll_indicators() {
    let models: Vec<Model> = (0..15)
        .map(|i| common::test_model(&format!("m-{i:02}")))
        .collect();
    let current = models[0].clone();
    let mut popup = ModelPopup::new(models, &current, Effort::Off, &[], false);
    let top = text(&popup);
    assert!(top.contains("15/15"), "{top}");
    assert!(top.contains("↓7"), "{top}");

    popup.handle_key(&key(KeyCodeValue::PageDown));
    let mid = text(&popup);
    assert!(mid.contains("↑1"), "{mid}");

    popup.handle_key(&key(KeyCodeValue::End));
    let bot = text(&popup);
    assert!(bot.contains("faux/m-14"), "{bot}");
    assert!(bot.contains("↑7"), "{bot}");
    assert!(!bot.contains("↓"), "{bot}");

    popup.handle_key(&key(KeyCodeValue::Home));
    assert!(text(&popup).contains("faux/m-00"));
}

#[test]
fn esc_and_left_in_effort_stage_step_back_and_preserve_query() {
    let a = reasoning("alpha", Some(json!({"xhigh": "xhigh"})));
    let b = reasoning("beta", None);
    let mut popup = ModelPopup::new(vec![a.clone(), b], &a, Effort::Medium, &[], false);
    for ch in "alp".chars() {
        popup.handle_key(&key(KeyCodeValue::Char(ch)));
    }
    assert!(matches!(
        popup.handle_key(&key(KeyCodeValue::Enter)),
        PopupResult::Open
    ));
    assert!(text(&popup).contains("← reasoning for faux/alpha"));

    assert!(matches!(
        popup.handle_key(&key(KeyCodeValue::Esc)),
        PopupResult::Open
    ));
    let back = text(&popup);
    assert!(back.contains("model alp"), "{back}");
    assert!(back.contains("faux/alpha"), "{back}");

    assert!(matches!(
        popup.handle_key(&key(KeyCodeValue::Esc)),
        PopupResult::Close
    ));
}

#[test]
fn ctrl_w_deletes_last_query_word() {
    let a = routed("anthropic", "claude-sonnet-4");
    let b = routed("anthropic", "claude-haiku-4");
    let mut popup = ModelPopup::new(vec![a.clone(), b], &a, Effort::Off, &[], false);
    for ch in "ant haiku".chars() {
        let code = if ch == ' ' {
            KeyCodeValue::Space
        } else {
            KeyCodeValue::Char(ch)
        };
        popup.handle_key(&key(code));
    }
    assert!(text(&popup).contains("1/2"));
    popup.handle_key(&ctrl(KeyCodeValue::Char('w')));
    let after = text(&popup);
    assert!(after.contains("model ant"), "{after}");
    assert!(after.contains("2/2"), "{after}");
}

#[test]
fn mouse_scroll_hover_click_back_and_outside_close() {
    let models: Vec<Model> = (0..12)
        .map(|i| reasoning(&format!("m-{i:02}"), None))
        .collect();
    let current = models[0].clone();
    let mut popup = ModelPopup::new(models, &current, Effort::Medium, &[], false);
    let area = ratatui::layout::Rect::new(0, 10, 80, 9);

    // Wheel scrolls viewport down by 3 without moving selection
    assert!(matches!(
        popup.handle_mouse(BottomMouse::ScrollDown, area),
        PopupResult::Open
    ));
    let scrolled = text(&popup);
    assert!(scrolled.contains("↑3"), "{scrolled}");
    assert!(scrolled.contains("faux/m-03"), "{scrolled}");

    // Hover on first visible row (y = 11 -> m-03) highlights without stealing Enter
    let theme = Theme::new(ColorTier::TrueColor, true);
    popup.handle_mouse(BottomMouse::Moved(4, 11), area);
    let lines = popup.lines(80, &theme);
    assert_eq!(lines[1].spans[0].style.bg, Some(theme.selection_bg()));

    // Click row 1 (y = 11 -> m-03) opens effort stage for m-03
    assert!(matches!(
        popup.handle_mouse(BottomMouse::Down(4, 11), area),
        PopupResult::Open
    ));
    assert!(text(&popup).contains("← reasoning for faux/m-03"));

    // Click effort header (y = 10) steps back to model list
    assert!(matches!(
        popup.handle_mouse(BottomMouse::Down(4, 10), area),
        PopupResult::Open
    ));
    assert!(text(&popup).contains("model "));

    // Click row 1 again -> effort stage -> click effort row 0 (off) commits
    popup.handle_mouse(BottomMouse::Down(4, 11), area);
    assert!(matches!(
        popup.handle_mouse(BottomMouse::Down(4, 11), area),
        PopupResult::Close
    ));
    assert_eq!(
        popup.chosen.as_ref().map(|(m, e)| (m.id.as_str(), *e)),
        Some(("m-03", Effort::Off))
    );

    // Click outside area closes without choosing
    let mut popup2 = ModelPopup::new(vec![current.clone()], &current, Effort::Medium, &[], false);
    assert!(matches!(
        popup2.handle_mouse(BottomMouse::Down(4, 2), area),
        PopupResult::Close
    ));
    assert!(popup2.chosen.is_none());
}

#[test]
fn solo_tui_terminal_mouse_events_scroll_and_hover_the_model_picker()
-> Result<(), Box<dyn std::error::Error>> {
    if common::isolated(
        "model_picker::solo_tui_terminal_mouse_events_scroll_and_hover_the_model_picker",
    )? {
        return Ok(());
    }
    install_keyed_and_unkeyed_providers()?;
    let model = yi_runtime::resolve_model("keyed", "present").ok_or("picker model missing")?;
    let theme = Theme::new(ColorTier::TrueColor, true);
    let mut app = App::new(
        TuiOptions {
            model,
            session_name: "solo-mouse".to_owned(),
            ..common::options()
        },
        theme,
        default_keymap(),
        80,
    );
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    handle_terminal_event(
        &mut app,
        &tx,
        Event::Key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT)),
    );
    let _ = common::live_rows(&mut app)?;
    let area = app.bottom_area().ok_or("bottom hit rect")?;
    handle_terminal_event(
        &mut app,
        &tx,
        Event::Mouse(ratatui::crossterm::event::MouseEvent {
            kind: ratatui::crossterm::event::MouseEventKind::ScrollDown,
            column: area.x,
            row: area.y,
            modifiers: KeyModifiers::NONE,
        }),
    );
    let scrolled = common::live_rows(&mut app)?.join("\n");
    assert!(
        scrolled.contains("↑3"),
        "wheel did not scroll picker: {scrolled}"
    );
    handle_terminal_event(
        &mut app,
        &tx,
        Event::Mouse(ratatui::crossterm::event::MouseEvent {
            kind: ratatui::crossterm::event::MouseEventKind::Moved,
            column: area.x,
            row: area.y.saturating_add(1),
            modifiers: KeyModifiers::NONE,
        }),
    );
    let mut terminal = yi_tui::terminal::Terminal::new(common::VT100Backend::new(80, 24), 4)?;
    yi_tui::render::draw(&mut app, &mut terminal, None);
    let hovered = terminal
        .backend()
        .bgcolor(area.y.saturating_add(1), area.x)
        .ok_or("hovered model cell")?;
    assert_ne!(
        hovered,
        vt100::Color::Default,
        "hover did not highlight picker row"
    );
    handle_terminal_event(
        &mut app,
        &tx,
        Event::Mouse(ratatui::crossterm::event::MouseEvent {
            kind: ratatui::crossterm::event::MouseEventKind::Down(
                ratatui::crossterm::event::MouseButton::Left,
            ),
            column: area.x,
            row: area.bottom(),
            modifiers: KeyModifiers::NONE,
        }),
    );
    assert!(!app.bottom_open(), "mouse click outside closed solo picker");
    Ok(())
}

#[test]
fn antigravity_picker_offers_only_the_families_and_their_real_tiers()
-> Result<(), Box<dyn std::error::Error>> {
    let neon = yi_runtime::resolve_model("antigravity", "gemini-4-neon")
        .ok_or("antigravity/gemini-4-neon is missing")?;
    let mut popup = ModelPopup::new(vec![neon.clone()], &neon, Effort::Medium, &[], false);
    let list = text(&popup);
    assert!(list.contains("antigravity/gemini-4-neon"), "{list}");
    assert!(!list.contains("gemini-4-neon-high"), "{list}");
    assert!(matches!(
        popup.handle_key(&key(KeyCodeValue::Enter)),
        PopupResult::Open
    ));
    let shown = text(&popup);
    assert!(
        shown.contains("reasoning for antigravity/gemini-4-neon"),
        "{shown}"
    );
    assert!(!shown.contains("\n   off"), "{shown}");
    assert!(!shown.contains("\n   minimal"), "{shown}");
    assert!(shown.contains("\n   low"), "{shown}");
    assert!(shown.contains("\n   medium"), "{shown}");
    assert!(shown.contains("\n   high"), "{shown}");
    assert!(shown.contains("More reasoning"), "{shown}");
    for _ in 0..4 {
        popup.handle_key(&key(KeyCodeValue::Down));
    }
    assert!(matches!(
        popup.handle_key(&key(KeyCodeValue::Enter)),
        PopupResult::Open
    ));
    let advanced = text(&popup);
    assert!(advanced.contains("\n   xhigh"), "{advanced}");
    assert!(!advanced.contains("\n   max"), "{advanced}");
    Ok(())
}

fn somewhere(provider: &str, id: &str) -> Model {
    let mut model = common::test_model(id);
    model.provider = provider.to_owned();
    model
}

fn first_place(shown: &str, key: &str, other: &str) -> Result<bool, Box<dyn std::error::Error>> {
    let at = |needle: &str| {
        shown
            .find(needle)
            .ok_or_else(|| format!("{needle} is not listed: {shown}"))
    };
    Ok(at(key)? < at(other)?)
}

/// "a" scores 13 on `a/b` and 10 on `faux/a`: three points one place of recency covers.
#[test]
fn recency_lifts_a_worse_match_over_a_stranger() -> Result<(), Box<dyn std::error::Error>> {
    let used = somewhere("faux", "a");
    let mut popup = ModelPopup::new(
        vec![somewhere("a", "b"), used.clone()],
        &used,
        Effort::Medium,
        &["faux/a".to_owned()],
        false,
    );
    popup.handle_key(&key(KeyCodeValue::Char('a')));
    let shown = text(&popup);
    assert!(
        first_place(&shown, "faux/a", "a/b")?,
        "recency did not lift the recent model: {shown}"
    );
    Ok(())
}

/// The bonus is bounded: a consecutive run scores 19 against 10 + 8 and keeps the top row.
#[test]
fn a_consecutive_run_still_outranks_recency() -> Result<(), Box<dyn std::error::Error>> {
    let used = somewhere("faux", "axb");
    let mut popup = ModelPopup::new(
        vec![somewhere("faux", "ab"), used.clone()],
        &used,
        Effort::Medium,
        &["faux/axb".to_owned()],
        false,
    );
    popup.handle_key(&key(KeyCodeValue::Char('a')));
    popup.handle_key(&key(KeyCodeValue::Char('b')));
    let shown = text(&popup);
    assert!(
        first_place(&shown, "faux/ab", "faux/axb")?,
        "recency outranked a better match: {shown}"
    );
    Ok(())
}

fn keyed(provider: &str, id: &str) -> Result<Model, Box<dyn std::error::Error>> {
    yi_runtime::resolve_model(provider, id)
        .ok_or_else(|| format!("{provider}/{id} is absent from the catalog").into())
}

fn press(app: &mut App, tx: &tokio::sync::mpsc::UnboundedSender<yi_tui::Command>, keys: &str) {
    for character in keys.chars() {
        handle_terminal_event(
            app,
            tx,
            Event::Key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE)),
        );
    }
    handle_terminal_event(
        app,
        tx,
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
}

fn picked(session: &str, model: Model) -> App {
    App::new(
        TuiOptions {
            model,
            session_name: session.to_owned(),
            ..common::options()
        },
        Theme::new(ColorTier::TrueColor, true),
        default_keymap(),
        80,
    )
}

/// The pick reaches `models.recent`, so the composer of the next session recommends it again.
#[test]
fn a_pick_is_remembered_for_the_next_session() -> Result<(), Box<dyn std::error::Error>> {
    if common::isolated("model_picker::a_pick_is_remembered_for_the_next_session")? {
        return Ok(());
    }
    let scratch = crate::scratch::Scratch::new("yi-recent-models")?;
    let home = scratch.home()?;
    // Invariant: the settings this test writes are its own file, never the runner's.
    unsafe { std::env::set_var("HOME", &home) };
    install_keyed_and_unkeyed_providers()?;
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();

    let mut app = picked("first", keyed("keyed", "present")?);
    press(&mut app, &tx, "/model");
    handle_terminal_event(
        &mut app,
        &tx,
        Event::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
    );
    handle_terminal_event(
        &mut app,
        &tx,
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    let written = yi_runtime::settings::user_config(&home)
        .ok_or("the config this run wrote is unreadable")?
        .models
        .and_then(|roles| roles.recent)
        .unwrap_or_default();
    assert_eq!(written.first().map(String::as_str), Some("keyed/m-01"));

    let mut next = picked("second", keyed("keyed", "m-03")?);
    press(&mut next, &tx, "/model");
    let shown = common::live_rows(&mut next)?.join("\n");
    assert!(
        first_place(&shown, "keyed/m-01", "keyed/m-02")?,
        "the model picked last session is not recommended again: {shown}"
    );
    Ok(())
}
