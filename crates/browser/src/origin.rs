//! A loopback HTTP origin for one folder: Moli refuses `file://`, so a visual's page is served
//! from here, and nothing outside the folder is ever readable through it.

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
    token: String,
    stop: Arc<AtomicBool>,
}

impl Origin {
    /// Serves `root` on `127.0.0.1` at a port the system picks, under a path only this
    /// process knows, so another local page cannot guess its way in.
    pub fn serve(root: &Path) -> std::io::Result<Self> {
        let root = std::fs::canonicalize(root)?;
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let addr = listener.local_addr()?;
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u32(std::process::id());
        let token = format!("{:016x}", hasher.finish());
        let stop = Arc::new(AtomicBool::new(false));
        let (seen, prefix) = (Arc::clone(&stop), format!("/{token}/"));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if seen.load(Ordering::Relaxed) {
                    return;
                }
                if let Ok(stream) = stream {
                    let _ = answer(stream, &root, &prefix);
                }
            }
        });
        Ok(Self { addr, token, stop })
    }

    /// The address of `path` under the folder, `index.html` for an empty one.
    #[must_use]
    pub fn url(&self, path: &str) -> String {
        format!(
            "http://{}/{}/{}",
            self.addr,
            self.token,
            path.trim_start_matches('/')
        )
    }

    /// Writes `html` as a page and serves its folder.
    pub fn page(html: &str) -> std::io::Result<Self> {
        let index = page_file(html)?;
        Self::serve(index.parent().unwrap_or(&index))
    }
}

/// Writes `html` as `index.html` in a folder named by its content under `~/.yi/visuals`, once,
/// and returns that file; a client opens it as `file://`, which a Moli page serves from here.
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
    if std::fs::read(&index).ok().as_deref() != Some(html.as_bytes()) {
        let staged = dir.join(format!("index.{}.tmp", std::process::id()));
        std::fs::write(&staged, html)?;
        std::fs::rename(&staged, &index)?;
    }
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

/// Characters of one fence drawn; a longer one is drawn as its code with the cap named.
pub const MAX_FENCE: usize = 16_384;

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

fn answer(mut stream: TcpStream, root: &Path, prefix: &str) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut line = String::new();
    BufReader::new(std::io::Read::take(&stream, MAX_LINE)).read_line(&mut line)?;
    let mut words = line.split_whitespace();
    let (method, target) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    let found = matches!(method, "GET" | "HEAD")
        .then(|| resolve(root, prefix, target))
        .flatten()
        .and_then(|path| std::fs::read(&path).ok().map(|body| (path, body)));
    let Some((path, body)) = found else {
        return stream.write_all(b"HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\n\r\n");
    };
    let head = format!(
        "HTTP/1.0 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\r\n",
        mime(&path),
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    if method == "GET" {
        stream.write_all(&body)?;
    }
    Ok(())
}

/// The file `target` names under `root`, or None: a wrong token, a byte outside a plain path,
/// a `.` or `..` part, or a path that leaves `root` once its symlinks resolve.
fn resolve(root: &Path, prefix: &str, target: &str) -> Option<PathBuf> {
    let path = target.split(['?', '#']).next()?.strip_prefix(prefix)?;
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/');
    if !path.chars().all(plain) || path.split('/').any(|part| part == "." || part == "..") {
        return None;
    }
    let path = if path.is_empty() || path.ends_with('/') {
        format!("{path}index.html")
    } else {
        path.to_owned()
    };
    let real = std::fs::canonicalize(root.join(path)).ok()?;
    (real.starts_with(root) && real.is_file()).then_some(real)
}

fn mime(path: &Path) -> &'static str {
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

    /// Dies with a page able to read a file beside its folder: by `..`, by an encoded `..`, by
    /// a symlink out, or without the token.
    #[test]
    fn only_the_folder_is_served_and_only_under_its_token() -> TestResult {
        let base = std::env::temp_dir().join(format!("yi-origin-{}", std::process::id()));
        let root = base.join("page");
        std::fs::create_dir_all(root.join("data"))?;
        std::fs::write(root.join("index.html"), "<p>tide</p>")?;
        std::fs::write(root.join("data/a.json"), "[1]")?;
        std::fs::write(base.join("secret.txt"), "key")?;
        std::os::unix::fs::symlink(base.join("secret.txt"), root.join("out.txt"))?;
        let origin = Origin::serve(&root)?;
        let page = origin.url("");
        let token = format!("/{}/", origin.token);
        let said = get(&origin, &token)?;
        assert!(
            said.starts_with("HTTP/1.0 200") && said.ends_with("<p>tide</p>"),
            "{said}"
        );
        assert!(said.contains("text/html"), "{said}");
        assert!(get(&origin, &format!("{token}data/a.json?x=1"))?.ends_with("[1]"));
        for refused in [
            format!("{token}../secret.txt"),
            format!("{token}%2e%2e/secret.txt"),
            format!("{token}out.txt"),
            "/index.html".to_owned(),
            "/0000000000000000/index.html".to_owned(),
        ] {
            let said = get(&origin, &refused)?;
            assert!(said.starts_with("HTTP/1.0 404"), "{refused}: {said}");
            assert!(!said.contains("key"), "{refused}");
        }
        assert!(page.starts_with("http://127.0.0.1:") && page.ends_with(&token));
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
