use crate::common;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

use serde_json::json;
use yi_tui::app::{App, TuiOptions};
use yi_tui::colors::{ColorTier, Theme};
use yi_tui::input::handle_terminal_event;
use yi_tui::keymap::{KeyCodeValue, SingleKey, default_keymap};
use yi_tui::model::{ModelPopup, advanced_hint, cycle_efforts, step_effort};
use yi_tui::popup::{BottomView, PopupResult};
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

#[test]
fn model_picker_hides_uncredentialed_providers() -> Result<(), Box<dyn std::error::Error>> {
    let providers: yi_types::config::Providers = serde_json::from_value(json!({
        "keyed": {
            "baseUrl": "https://keyed.invalid/v1",
            "apiKey": "test-key",
            "models": [{"id": "present", "contextWindow": 1, "maxTokens": 1}]
        },
        "unkeyed": {
            "baseUrl": "https://unkeyed.invalid/v1",
            "models": [{"id": "hidden", "contextWindow": 1, "maxTokens": 1}]
        }
    }))?;
    yi_runtime::set_custom_providers(&providers);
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
