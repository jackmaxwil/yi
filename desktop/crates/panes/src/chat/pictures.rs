//! A reply's `![alt](file)` drawn from its thread's folder, and opened in the web pane on a press.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rune::{Cursor, El, Image, ImageCache, SurfaceFit, el};
use rune_kit::ImageFrame;
use yd_core::reduce::cells::TOOL;
use yd_core::reduce::turns::ToolCall;
use yd_ui::win::Win;

/// The kinds the console draws too, so a reply reads the same in both clients.
const DRAWN: [&str; 4] = ["png", "jpg", "jpeg", "svg"];
const SIDE_PT: f32 = 640.0;

thread_local! {
    static CACHE: ImageCache = ImageCache::new(Arc::new(|| {}));
}

/// The picture `src` names under `folder`. The link is the model's words, so an absolute path,
/// a `..` or a link out of the folder draws nothing.
pub fn linked(folder: &str, src: &str) -> Option<PathBuf> {
    let path = Path::new(src.split(['?', '#']).next()?);
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    if !DRAWN.contains(&extension.as_str()) {
        return None;
    }
    let root = std::fs::canonicalize(folder).ok()?;
    let real = std::fs::canonicalize(root.join(path)).ok()?;
    real.starts_with(&root).then_some(real)
}

/// Decoded before it is drawn: the answer is kept as drawn, so a picture still decoding would
/// stay its broken-image glyph.
pub fn picture(folder: &str, src: &str) -> Option<Image> {
    let path = linked(folder, src)?;
    let image = CACHE.with(|cache| cache.file(&path, SIDE_PT, 2.0));
    let _ = image.wait();
    Some(image)
}

pub fn pressable(folder: String) -> impl Fn(El, &ImageFrame<'_>) -> El {
    move |image, frame| match linked(&folder, frame.src) {
        Some(path) => {
            image.on_press_tx(move |win: &mut Win, tx: &mut rune::Tx| open(win, tx, &path))
        }
        None => image,
    }
}

/// The pictures a finished tool returned, under its step, each opening in the web pane on a
/// press; a kernel cell's draw in its notebook, and a body a page could misread draws nothing.
pub fn returned(key: &str, call: &ToolCall) -> Vec<El> {
    if call.name == TOOL {
        return Vec::new();
    }
    let drawn = call.pictures().filter_map(|(at, picture)| {
        let key = format!("{key}.picture.{at}");
        let (image, (w, h)) = crate::ipython::pane::cell::load(&key, &picture)?;
        let page = yi_browser::picture_page(picture.mime, picture.data);
        let face = el().key(key).aspect_ratio(w as f32 / h.max(1) as f32);
        let face = face.w_full().max_w((w as f32).min(SIDE_PT));
        let face = face.pixels_fit(image.pixels(), SurfaceFit::Fit);
        Some(
            (face
                .cursor(Cursor::Pointer)
                .label("Open the picture in the web pane"))
            .on_press_tx(move |win: &mut Win, tx: &mut rune::Tx| {
                if let Ok(file) = yi_browser::page_file(&page) {
                    open(win, tx, &file);
                }
            }),
        )
    });
    drawn.collect()
}

fn open(win: &mut Win, tx: &mut rune::Tx, path: &Path) {
    use yd_core::command::table::{Run, Target};
    use yd_core::command::tools::web;
    let kind = yd_core::pane::PaneKind::Web;
    let Some(pane) = yd_ui::grid_view::view::show_pane(win, tx, kind) else {
        return;
    };
    let mut asked = Run::new(web::OPEN).on(Target::Pane(pane));
    asked.text = Some(format!("file://{}", path.display()));
    yd_ui::menu::command_box::run(win, tx, asked);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_link_resolves_only_inside_its_threads_folder()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = std::env::temp_dir().join(format!("yd-pictures-{}", std::process::id()));
        let folder = root.join("work");
        std::fs::create_dir_all(folder.join("out"))?;
        std::fs::write(folder.join("out/shot.PNG"), b"png")?;
        std::fs::write(folder.join("out/a.gif"), b"gif")?;
        std::fs::write(root.join("outside.png"), b"png")?;
        let folder_text = folder.to_string_lossy().into_owned();
        let found = linked(&folder_text, "out/shot.PNG?v=2");
        assert_eq!(
            found,
            Some(std::fs::canonicalize(folder.join("out/shot.PNG"))?)
        );
        assert_eq!(
            linked(&folder_text, "out/a.gif"),
            None,
            "a kind the console does not draw"
        );
        assert_eq!(
            linked(&folder_text, "../outside.png"),
            None,
            "out of the folder"
        );
        let absolute = root.join("outside.png").to_string_lossy().into_owned();
        assert_eq!(linked(&folder_text, &absolute), None, "an absolute path");
        assert_eq!(linked(&folder_text, "out/missing.png"), None);
        std::os::unix::fs::symlink(root.join("outside.png"), folder.join("out/link.png"))?;
        assert_eq!(
            linked(&folder_text, "out/link.png"),
            None,
            "a link out of the folder"
        );
        std::fs::remove_dir_all(&root)?;
        Ok(())
    }
}
