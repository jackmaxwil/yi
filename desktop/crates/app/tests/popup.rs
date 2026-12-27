//! A pop-up menu drawn in the window, as the phone draws every one: iOS has no menu of its own,
//! so the app's hook draws Rune's request. The headless app takes the same hook.

// Invariant: the window is drawn as `just scenes` draws it, a Mac's gate alone, as pictures are.
#![cfg(target_os = "macos")]

use std::error::Error;
use std::path::Path;
use std::process::Command;

type Check = Result<(), Box<dyn Error>>;

/// The element tree the window draws after each key in `keys` is tapped, the composer's controls
/// named by `part`, at an iPhone 17 Pro's 402 points, with its white space taken out.
fn tapped(part: &str, then: Option<&str>) -> Result<String, Box<dyn Error>> {
    let first = format!(r#"{{"t":0.2,"type":"tap","key":"chat-8.composer.{part}"}}"#);
    let next = then.map(|key| format!(r#",{{"t":0.6,"type":"tap","key":"{key}"}}"#));
    let name = format!("popup-{part}-{then:?}");
    drawn(&name, &format!("[{first}{}]", next.unwrap_or_default()))
}

/// The element tree the narrow window draws once the events of `script` have run, squashed.
#[allow(
    clippy::disallowed_methods,
    reason = "the test runs the app's own headless binary, as `just scenes` does"
)]
fn drawn(name: &str, script: &str) -> Result<String, Box<dyn Error>> {
    let name: String = name.chars().filter(char::is_ascii_alphanumeric).collect();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&dir)?;
    let (events, tree) = (dir.join("script.json"), dir.join("tree.json"));
    std::fs::write(&events, script)?;
    let ran = Command::new(env!("CARGO_BIN_EXE_yi-desktop"))
        .args([
            "--scene",
            "shell/narrow-composer",
            "--size",
            "402x874",
            "--at",
            "1.5",
        ])
        .arg("--script")
        .arg(&events)
        .arg("--tree")
        .arg(&tree)
        .output()?;
    if !ran.status.success() {
        return Err(String::from_utf8_lossy(&ran.stderr).into_owned().into());
    }
    let tree = std::fs::read_to_string(&tree)?;
    Ok(tree.split_whitespace().collect())
}

/// The label the window's menu row for `id` carries, as the tree writes it, squashed.
fn item(tree: &str, id: &str, label: &str) -> bool {
    let label: String = label.split_whitespace().collect();
    tree.contains(&format!(
        r#""key":"window.popup-item-{id}","label":"{label}""#
    ))
}

#[test]
fn the_plus_menu_and_the_model_picker_are_drawn_in_the_window() -> Check {
    let plus = tapped("plus", None)?;
    for (id, label) in [
        ("attach.image", "Attach Image"),
        ("attach.file", "Attach File"),
        ("go.view", "View · Compact ›"),
    ] {
        assert!(item(&plus, id, label), "{id} in the plus menu");
    }
    let mut rows: Vec<&str> = plus
        .split(r#""key":"window.popup-item-"#)
        .skip(1)
        .filter_map(|r| r.split('"').next())
        .collect();
    rows.sort_unstable();
    rows.dedup();
    let rows = rows.len();
    assert!(
        rows <= 6,
        "a row a setting, not its every choice: {rows} rows"
    );
    // A setting's row opens its choices in the menu's place, with the way back on top.
    let view = tapped("plus", Some("window.popup-item-go.view"))?;
    assert!(item(&view, "back", "‹ View"), "the way back");
    assert!(item(&view, "view=verbose", "Verbose"), "the choices");
    // Incident: on the menu token's own 0.98 the command card and the composer read through it.
    let fill = plus
        .split(r#","key":"window.popup-menu""#)
        .next()
        .and_then(|t| t.rsplit('"').nth(1));
    assert!(
        fill.is_some_and(|fill| fill.ends_with("ff")),
        "an opaque menu, not {fill:?}"
    );
    // A phone's model picker is a row of the plus menu.
    let model = tapped("plus", Some("window.popup-item-picker.model"))?;
    let id = "model=deepseek/deepseek-v4.1-flash-1017";
    assert!(
        item(&model, id, "DeepSeek V4.1 Flash 1017"),
        "the model picker, drawn"
    );
    Ok(())
}

/// The Mac's checker answers on the main thread alone, so the app itself is asked, not a runtime.
#[test]
fn a_misspelled_word_in_the_composer_offers_the_macs_guesses_in_its_menu() -> Check {
    // Joined here so the repository's own spelling scan does not refuse the typo.
    let typo = ["rec", "ieve"].concat();
    let input = "chat-8.composer.input";
    let typed = format!(
        r#"{{"t":0.1,"type":"tap","key":"{input}"}},{{"t":0.3,"type":"type","text":"{typo}"}},{{"t":0.7,"type":"double-click","key":"{input}"}},{{"t":1.1,"type":"secondary-click","key":"{input}"}}"#
    );
    let menu = drawn("spelling-menu", &format!("[{typed}]"))?;
    assert!(item(&menu, "suggestion-0", "receive"), "the first guess");
    let pick = r#"{"t":1.3,"type":"tap","key":"window.popup-item-suggestion-0"}"#;
    let picked = drawn("spelling-pick", &format!("[{typed},{pick}]"))?;
    assert!(!picked.contains(&typo), "the guess replaces the word");
    Ok(())
}
