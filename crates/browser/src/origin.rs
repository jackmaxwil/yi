//! A loopback HTTP origin for one file: Moli refuses `file://`, so a page on disk is served from
//! here, and nothing but that file, not even its neighbours, is ever readable through it.

use std::hash::{BuildHasher, Hasher};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// A request line past this is refused; a page's own paths are short.
const MAX_LINE: u64 = 8 * 1024;

pub struct Origin {
    addr: SocketAddr,
    path: String,
    stop: Arc<AtomicBool>,
}

impl Origin {
    /// Serves the one file `file` on `127.0.0.1` at a port the system picks, under a path only
    /// this process knows. Incident: a folder origin let a page read every file beside it.
    pub fn serve(file: &Path) -> std::io::Result<Self> {
        let file = std::fs::canonicalize(file)?;
        let name = (file.file_name().filter(|_| file.is_file()))
            .ok_or_else(|| std::io::Error::other(format!("{} is not a file", file.display())))?;
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let addr = listener.local_addr()?;
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u32(std::process::id());
        let path = format!(
            "/{:016x}/{}",
            hasher.finish(),
            encode(name.as_encoded_bytes())
        );
        let stop = Arc::new(AtomicBool::new(false));
        let (seen, served) = (Arc::clone(&stop), path.clone());
        std::thread::Builder::new().spawn(move || {
            for stream in listener.incoming() {
                if seen.load(Ordering::Relaxed) {
                    return;
                }
                match stream {
                    Ok(stream) => drop(answer(stream, &file, &served)),
                    // Out of files: an accept tried again at once would spin a core.
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
                }
            }
        })?;
        Ok(Self { addr, path, stop })
    }

    /// The file's address.
    #[must_use]
    pub fn url(&self) -> String {
        format!("http://{}{}", self.addr, self.path)
    }

    /// Writes `html` as a page and serves it.
    pub fn page(html: &str) -> std::io::Result<Self> {
        Self::serve(&page_file(html)?)
    }
}

/// Every byte but an unreserved one as `%XX`, so a browser sends the path back as written.
fn encode(name: &[u8]) -> String {
    name.iter()
        .map(|&byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-' | b'~' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// Writes `html` in a folder named by its content under `~/.yi/visuals`, which a Moli page serves.
/// Written at each showing, so a page still shown is never one the sweep finds unused.
pub fn page_file(html: &str) -> std::io::Result<PathBuf> {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hasher.write(html.as_bytes());
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| std::io::Error::other("HOME is unset, so no visuals folder"))?;
    let dir = home
        .join(".yi/visuals")
        .join(format!("{:016x}", hasher.finish()));
    std::fs::create_dir_all(&dir)?;
    let index = dir.join("index.html");
    static STAGED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nth = STAGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let staged = dir.join(format!("index.{}-{nth}.tmp", std::process::id()));
    std::fs::write(&staged, html)?;
    std::fs::rename(&staged, &index)?;
    Ok(index)
}

/// A display body as a whole page: an SVG sits in an empty body, HTML is served as written.
#[must_use]
pub fn page_html(mime: &str, body: &str) -> String {
    match mime {
        "image/svg+xml" => format!(
            "<!doctype html><meta charset=utf-8><body style=\"margin:0;background:#fff\">{body}</body>"
        ),
        _ => body.to_owned(),
    }
}

/// A picture fitted to a page; a tool's `data` is checked by [`yi_types::image::is_page_picture`] first.
#[must_use]
pub fn picture_page(mime: &str, data: &str) -> String {
    format!(
        "<img alt=\"\" src=\"data:{mime};base64,{data}\" \
         style=\"display:block;max-width:100%;max-height:100vh\">"
    )
}

/// Characters of one fence drawn; a longer one is drawn as its code with the cap named.
pub const MAX_FENCE: usize = 16_384;

/// Whether a fence's body is small enough to draw.
#[must_use]
pub fn fits(body: &str) -> bool {
    body.chars().nth(MAX_FENCE).is_none()
}

/// The `html` and `svg` fences in a reply's markdown, as `(mime, body)` in order; a fence still
/// open at the end (a reply mid-stream) is not one yet.
#[must_use]
pub fn visual_fences(markdown: &str) -> Vec<(&'static str, String)> {
    let mut found = Vec::new();
    let mut open: Option<(&'static str, String, usize)> = None;
    for line in markdown.lines() {
        let trimmed = line.trim_start();
        let ticks = trimmed.chars().take_while(|c| *c == '`').count();
        match &mut open {
            None if ticks >= 3 => {
                let mime = match trimmed.get(ticks..).map(str::trim) {
                    Some("html") => "text/html",
                    Some("svg") => "image/svg+xml",
                    _ => "",
                };
                open = Some((mime, String::new(), ticks));
            }
            None => {}
            Some((mime, body, fence))
                if ticks >= *fence && trimmed.trim_matches('`').is_empty() =>
            {
                if !mime.is_empty() && !body.trim().is_empty() {
                    found.push((*mime, std::mem::take(body)));
                }
                open = None;
            }
            Some((_, body, _)) => {
                body.push_str(line);
                body.push('\n');
            }
        }
    }
    found
}

impl Drop for Origin {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.addr);
    }
}

fn answer(mut stream: TcpStream, file: &Path, served: &str) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut line = String::new();
    BufReader::new(std::io::Read::take(&stream, MAX_LINE)).read_line(&mut line)?;
    let mut words = line.split_whitespace();
    let (method, target) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    let asked = target.split(['?', '#']).next().unwrap_or_default();
    let found = (matches!(method, "GET" | "HEAD") && asked == served)
        .then(|| std::fs::read(file).ok())
        .flatten();
    let Some(body) = found else {
        return stream.write_all(b"HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\n\r\n");
    };
    let head = format!(
        "HTTP/1.0 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\r\n",
        mime(file),
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    if method == "GET" {
        stream.write_all(&body)?;
    }
    Ok(())
}

pub fn mime(path: &Path) -> &'static str {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("csv" | "txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn get(origin: &Origin, target: &str) -> Result<String, Box<dyn std::error::Error>> {
        let mut stream = TcpStream::connect(origin.addr)?;
        stream.write_all(format!("GET {target} HTTP/1.0\r\n\r\n").as_bytes())?;
        let mut said = String::new();
        stream.read_to_string(&mut said)?;
        Ok(said)
    }

    /// Dies with a page shown again left as old as its first showing, which the sweep removes.
    #[test]
    fn a_page_shown_again_is_as_new_as_this_showing() -> TestResult {
        let html = format!("<p>{}</p>", std::process::id());
        let page = page_file(&html)?;
        let dir = page.parent().ok_or("no folder")?;
        let old = std::time::UNIX_EPOCH;
        std::fs::File::open(dir)?.set_modified(old)?;
        assert_eq!(page_file(&html)?, page);
        assert!(std::fs::metadata(dir)?.modified()? > old);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    /// Dies with a page able to read a file beside it (a neighbour, `..`, an encoded `..`),
    /// with no token needed, or with a name holding a space unreachable at its own address.
    #[test]
    fn only_the_one_file_is_served_and_only_under_its_token() -> TestResult {
        let base = std::env::temp_dir().join(format!("yi-origin-{}", std::process::id()));
        let root = base.join("page");
        std::fs::create_dir_all(root.join("data"))?;
        std::fs::write(root.join("a b.html"), "<p>tide</p>")?;
        std::fs::write(root.join("data/a.json"), "[1]")?;
        std::fs::write(root.join(".env"), "key")?;
        std::fs::write(base.join("secret.txt"), "key")?;
        let origin = Origin::serve(&root.join("a b.html"))?;
        let page = origin.url();
        assert!(page.starts_with("http://127.0.0.1:"), "{page}");
        let own = origin.path.clone();
        assert!(
            page.ends_with(&own) && own.ends_with("/a%20b.html"),
            "{page}"
        );
        let said = get(&origin, &format!("{own}?x=1"))?;
        assert!(
            said.starts_with("HTTP/1.0 200") && said.ends_with("<p>tide</p>"),
            "{said}"
        );
        assert!(said.contains("text/html"), "{said}");
        let token = own.trim_end_matches("a%20b.html");
        for refused in [
            format!("{token}data/a.json"),
            format!("{token}.env"),
            format!("{token}../secret.txt"),
            format!("{token}%2e%2e/secret.txt"),
            format!("{token}a b.html"),
            "/a%20b.html".to_owned(),
            "/0000000000000000/a%20b.html".to_owned(),
        ] {
            let said = get(&origin, &refused)?;
            assert!(said.starts_with("HTTP/1.0 404"), "{refused}: {said}");
            assert!(!said.contains("key") && !said.contains("[1]"), "{refused}");
        }
        assert!(Origin::serve(&root).is_err(), "a folder is no page");
        std::fs::remove_dir_all(&base)?;
        Ok(())
    }

    /// Dies with a reply's chart lost (an `html` or `svg` fence not found), a plain code fence
    /// taken for a visual, or a fence still streaming drawn half-written.
    #[test]
    fn only_closed_html_and_svg_fences_are_visuals() {
        let reply = "Here:\n\n```html\n<b>tide</b>\n```\n\n```rust\nfn main() {}\n```\n\n\
                     ````svg\n<svg>\n```\n</svg>\n````\n\n```html\n<i>still";
        assert_eq!(
            visual_fences(reply),
            [
                ("text/html", "<b>tide</b>\n".to_owned()),
                ("image/svg+xml", "<svg>\n```\n</svg>\n".to_owned()),
            ]
        );
        assert!(
            visual_fences("```html\n\n```").is_empty(),
            "an empty fence is no visual"
        );
    }
}
