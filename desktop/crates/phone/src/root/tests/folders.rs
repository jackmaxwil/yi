//! New chat's folder menu on a phone, against the folders the settings know.

use std::error::Error;
use std::path::PathBuf;

use yd_panes::new_chat::view::{FOLDERS, PROJECT, record};

use super::Phone;

type Check = Result<(), Box<dyn Error>>;

/// Eight folders, newest last, each a real directory: a folder that is gone is not offered.
fn known(phone: &Phone) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let root = std::env::temp_dir().join(format!("yi-phone-folders-{}", std::process::id()));
    let made: Vec<PathBuf> = (1..=8).map(|n| root.join(format!("work-{n}"))).collect();
    for folder in &made {
        std::fs::create_dir_all(folder)?;
        record(&phone.runtime.state, &folder.display().to_string());
    }
    Ok(made)
}

/// Dies with "no row for work-8 in the folder menu": the chip opened the plain full-width popup.
/// A phone's is six folders over where each sits, More…, Other folder, as wide as its rows.
#[test]
fn the_folder_chip_opens_an_ios_menu_of_six_folders() -> Check {
    let mut phone = Phone::bare()?;
    let made = known(&phone)?;
    phone.frame();
    phone.press(PROJECT)?;
    phone.frame();
    let shown = phone.runtime.elements();
    let row = |name: &str| {
        let key = format!("{FOLDERS}.{name}");
        shown
            .iter()
            .find(|e| e.key.as_deref() == Some(key.as_str()))
    };
    let newest = row("work-8").ok_or("no row for work-8 in the folder menu")?;
    let tree = phone.runtime.accessibility_tree();
    let ticked = tree.nodes.iter().find(|(_, n)| n.label() == Some("work-8"));
    let ticked = ticked.and_then(|(_, n)| n.toggled());
    assert_eq!(
        ticked,
        Some(rune::accesskit::Toggled::True),
        "the newest folder is not checked"
    );
    assert!(
        row("work-2").is_none(),
        "seven folders listed: at most six are"
    );
    let parent = made[7]
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let words: Vec<&str> = shown.iter().filter_map(|e| e.text.as_deref()).collect();
    assert!(
        words
            .iter()
            .any(|w| parent.ends_with(w.trim_start_matches('~'))),
        "no row says where its folder sits"
    );
    row("more").ok_or("no More… past six folders")?;
    row("other").ok_or("no Other folder")?;
    let k = phone.runtime.zoom();
    let [_, _, wide, _] = newest.rect;
    assert!(
        wide < super::SIZE.0 / k * 0.85,
        "the menu spans the window: {wide}"
    );
    Ok(())
}
