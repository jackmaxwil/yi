//! A browser page that lives on the far host: its frames heard as `_yi/page` notifications,
//! each acknowledged so the host sends the newest next, and a finger's input sent back.

use std::path::Path;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use yd_core::feed::SourceCmd;
use yd_core::ids::ThreadId;
use yd_core::inbox::{Closed, FeedTx};
use yd_core::wire::frame::Refusal;
use yd_core::wire::request::{MAX_HTML, PAGE, PAGE_CLOSE, PAGE_INPUT, PAGE_OPEN};
use yd_sources::browser::{KeyInput, KeyKind, Missing, MouseInput, MouseKind, Page, Update, serve};
use yd_sources::lsp::protocol::path_of;
use yd_ui::screen::surface::Screen;
use yi_types::acp_page::PageAnswer;

use super::{Host, UNKNOWN_METHOD, address, plain, relative, until, whole};

/// How often an open page tells the host it is still watched: the host closes a page it has
/// not heard from in ten minutes, and a person reading sends nothing else.
#[cfg(not(test))]
const ALIVE: Duration = Duration::from_secs(20);
#[cfg(test)]
const ALIVE: Duration = Duration::from_millis(200);
/// A press and a release this many CSS pixels apart are still one tap.
const TAP: u32 = 8;

/// Whether this is an iPhone and no iPad: a size cannot say, for an iPad's keyboard leaves its
/// page as low as a phone's. A simulator's own model is the Mac's.
fn iphone() -> bool {
    let simulated = std::env::var("SIMULATOR_MODEL_IDENTIFIER").ok();
    modelled(
        rustix::system::uname().machine().to_bytes(),
        simulated.as_deref(),
    )
}

/// [`iphone`] of the kernel's machine name, and of the model a simulator plays.
fn modelled(machine: &[u8], simulated: Option<&str>) -> bool {
    let is = |model: &[u8]| model.starts_with(b"iPhone");
    is(machine) || simulated.is_some_and(|model| is(model.as_bytes()))
}

/// One page on the host, under its feed's own number, so a page opened again after a lost
/// link or a closed engine takes the place of the one before and never a second place.
struct FarPage {
    host: Host,
    session: ThreadId,
    page: u64,
    heard: Receiver<Value>,
    press: Option<(u32, u32)>,
    size: (u32, u32),
    /// The display's pixels to one of the page's. A page at rest is drawn at it; one that moves
    /// comes a pixel a point, so a scroll over a relay stays light.
    scale: u32,
    /// Whether sites are told the page is on an iPhone.
    phone: bool,
    /// Why a page file could not be sent, said at the next poll as the page's end.
    failed: Option<String>,
    /// The newest frame drawn, which a keep-alive names again in case its first word was lost.
    drawn: Option<u64>,
    alive: Instant,
    /// The number of the last question asked of the page.
    asked: u64,
}

/// What `_yi/page_open` is sent for `url`: the address, or a page file as `html`, read from this
/// client's disk when it is there, else from the host's, where the agent writes a report.
fn asked(host: &Host, session: &ThreadId, url: &str) -> Result<Value, Missing> {
    let Some(path) = url.split(['?', '#']).next().and_then(path_of) else {
        return Ok(json!({ "url": url }));
    };
    let too_big = || Missing::Host(format!("the page is over {MAX_HTML} bytes (MAX_HTML)"));
    let html = match std::fs::metadata(&path) {
        Ok(meta) if usize::try_from(meta.len()).map_or(true, |size| size > MAX_HTML) => {
            return Err(too_big());
        }
        Ok(_) => std::fs::read_to_string(&path)
            .map_err(|error| Missing::Host(format!("{}: {error}", path.display())))?,
        Err(_) => host_file(host, session, &path)?,
    };
    match html.len() > MAX_HTML {
        true => Err(too_big()),
        false => Ok(json!({ "html": html })),
    }
}

/// A page file on the host, read by its `local://` address: the host's read serves no `file://`,
/// so only a file inside the session's folder can be read.
fn host_file(host: &Host, session: &ThreadId, path: &Path) -> Result<String, Missing> {
    let folder = host.folder();
    let rel = path
        .to_str()
        .zip(folder.as_deref())
        .and_then(|(path, root)| relative(root, path));
    let Some(rel) = rel else {
        let at = folder.map_or("none is named".to_owned(), |root| {
            root.display().to_string()
        });
        return Err(Missing::Host(format!(
            "{} is outside the session's folder ({at}), which is all the host reads for a phone",
            path.display()
        )));
    };
    whole(host, session, &address(&rel, false), MAX_HTML).map_err(Missing::Host)
}

impl FarPage {
    fn open(
        host: &Host,
        session: ThreadId,
        page: u64,
        url: &str,
        (size, scale): ((u32, u32), u32),
        phone: bool,
    ) -> Result<Self, Missing> {
        // Heard before the open is sent, so the first frame has somewhere to go.
        let heard = host.asker.hear(PAGE);
        let mut far = Self {
            host: host.clone(),
            session,
            page,
            heard,
            press: None,
            size,
            scale,
            phone,
            failed: None,
            drawn: None,
            alive: Instant::now(),
            asked: 0,
        };
        far.send(url)?;
        Ok(far)
    }

    /// Opens `url` under this page's number; the host closes what the number named before.
    fn send(&mut self, url: &str) -> Result<(), Missing> {
        let mut params = asked(&self.host, &self.session, url)?;
        (params["page"], params["jpeg"]) = (json!(self.page), json!(true));
        (params["width"], params["height"]) = (json!(self.size.0), json!(self.size.1));
        (params["scale"], params["phone"]) = (json!(self.scale), json!(self.phone));
        let sent = self.host.ask(&self.session, PAGE_OPEN, params);
        let answer = sent.and_then(|pending| pending.wait(until()));
        // The host's own words: its wall's refusal names the entry; a host too old says so.
        answer.map(drop).map_err(|why| match why {
            Refusal::Server { code, .. } if code == UNKNOWN_METHOD => {
                Missing::Host(plain(&self.host, &why))
            }
            Refusal::Server { message, .. } => Missing::Host(message),
            other => Missing::Host(other.to_string()),
        })
    }

    fn tell(&self, method: &str, key: &str, value: Value) {
        let mut params = json!({"sessionId": self.session.as_str(), "page": self.page});
        params[key] = value;
        // A send refused is a link that is down, which the page's own end will say.
        self.host.asker.notify(method, params).ok();
    }

    fn input(&self, input: Value) {
        self.tell(PAGE_INPUT, "input", input);
    }
}

impl Drop for FarPage {
    fn drop(&mut self) {
        self.tell(PAGE_CLOSE, "page", json!(self.page));
    }
}

impl Page for FarPage {
    fn poll(&mut self) -> Vec<Update> {
        let mut updates: Vec<Update> = self.failed.take().map(Update::Failed).into_iter().collect();
        // Every page's notes are heard; another page's are that page's to read.
        let mine = |note: &Value| note.get("page").and_then(Value::as_u64) == Some(self.page);
        let notes: Vec<Value> = self.heard.try_iter().filter(mine).collect();
        for mut note in notes {
            let seq = note.get("seq").and_then(Value::as_u64);
            let mut text = |key: &str| match note.get_mut(key).map(Value::take) {
                Some(Value::String(text)) => Some(text),
                _ => None,
            };
            let (data, url, said, closed) =
                (text("data"), text("url"), text("note"), text("closed"));
            if let (Some(data), Some(seq)) = (data, seq) {
                self.drawn = Some(seq);
                self.tell(PAGE_INPUT, "seen", json!(seq));
                updates.push(Update::Frame(data));
            }
            updates.extend(url.map(Update::Url));
            updates.extend(said.map(Update::PageError));
            updates.extend(closed.map(Update::Failed));
            let answer = note.get_mut("answer").map(Value::take);
            if let Some(answer) = answer.and_then(|a| serde_json::from_value::<PageAnswer>(a).ok())
            {
                let said = answer.result.ok_or(answer.error.unwrap_or_default());
                updates.push(Update::Answer(answer.id, said));
            }
        }
        if self.alive.elapsed() >= ALIVE {
            self.alive = Instant::now();
            match self.drawn {
                Some(seq) => self.tell(PAGE_INPUT, "seen", json!(seq)),
                None => self.tell(PAGE_INPUT, "page", json!(self.page)),
            }
        }
        updates
    }

    fn navigate(&mut self, url: &str) {
        if url.starts_with("file://") {
            self.failed = self.send(url).err().map(|why| why.to_string());
        } else {
            self.input(json!({"kind": "go", "url": url}));
        }
    }

    fn go(&mut self, step: i64) {
        let kind = if step < 0 { "back" } else { "forward" };
        self.input(json!({ "kind": kind }));
    }

    fn reload(&mut self) {
        self.input(json!({"kind": "reload"}));
    }

    fn resize(&mut self, size: (u32, u32), scale: u32) {
        (self.size, self.scale) = (size, scale);
        self.input(json!({"kind": "size", "width": size.0, "height": size.1, "scale": scale}));
    }

    fn text(&mut self, text: &str) {
        self.input(json!({"kind": "text", "text": text}));
    }

    /// A finger taps and scrolls: a press and its release at one place are a tap, the wheel a
    /// scroll, and a drag is not carried.
    fn mouse(&mut self, input: &MouseInput) {
        let at = (input.x, input.y);
        match input.kind {
            MouseKind::MousePressed => self.press = Some(at),
            MouseKind::MouseReleased => {
                let near = |(x, y): (u32, u32)| x.abs_diff(at.0) <= TAP && y.abs_diff(at.1) <= TAP;
                if self.press.take().is_some_and(near) {
                    self.input(json!({"kind": "tap", "x": at.0, "y": at.1}));
                }
            }
            MouseKind::MouseWheel => self.input(json!({
                "kind": "scroll", "x": at.0, "y": at.1, "dx": input.delta_x, "dy": input.delta_y,
            })),
            MouseKind::MouseMoved => {}
        }
    }

    fn key(&mut self, input: &KeyInput) {
        if input.kind == KeyKind::KeyDown {
            self.input(json!({"kind": "key", "key": input.key}));
        }
    }

    fn ask(&mut self, args: &Map<String, Value>) -> u64 {
        self.asked = self.asked.saturating_add(1);
        self.input(json!({"kind": "ask", "id": self.asked, "args": args}));
        self.asked
    }
}

/// A page of the `web` family on the host, drawn to the screen the app named for its feed.
pub fn page(host: &Host, out: FeedTx, cmds: Receiver<SourceCmd>) -> Result<(), Closed> {
    page_on(host, iphone(), out, cmds)
}

fn page_on(host: &Host, phone: bool, out: FeedTx, cmds: Receiver<SourceCmd>) -> Result<(), Closed> {
    let screen = host.screen(out.id());
    let number = u64::from(out.id().instance).saturating_add(1);
    let laid = screen.clone();
    let launch = |url: &str, size, scale| {
        let none = || Missing::Host("a host page opens in a session, and none is shown".to_owned());
        FarPage::open(
            host,
            host.session().ok_or_else(none)?,
            number,
            url,
            (size, scale),
            phone,
        )
    };
    let show = move |png: Vec<u8>, points| match &screen {
        Some(screen) => {
            let shown = screen.push_page(&png, points);
            shown.map_err(|why| why.to_string())
        }
        None => Ok(()),
    };
    let glass = || laid.as_ref().map_or(0, Screen::glass);
    serve(launch, show, glass, out, cmds)
}

#[cfg(test)]
pub(super) mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::Shutdown;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;
    use std::sync::mpsc::{Sender, channel, sync_channel};
    use std::time::{Duration, Instant};

    use yd_core::command::{
        table::Run,
        tools::{design, web},
    };
    use yd_core::feed::{FeedStatus, Pointer, ScreenInput, WEB};
    use yd_core::ids::RowId;
    use yd_core::inbox::inbox;
    use yd_core::model::Model;
    use yd_core::row::Row;
    use yd_core::row::Rows;
    use yd_core::wire::client::{Client, Config, Link, Stream};
    use yd_core::wire::event::Down;
    use yd_core::wire::request::{FEED, FEED_GET, READ};
    use yd_ui::screen::surface::Screen;

    use super::*;

    type Check = Result<(), Box<dyn std::error::Error>>;

    /// One frame of a 390 by 700 page as the host sent it: written by `yi-runtime`'s journey
    /// `a_tap_on_a_real_page_is_answered_over_a_held_link` on the pinned page engine.
    const FRAME: &str = include_str!("../../../../../fixtures/wire/host-page-frame.b64");
    /// The same page as a photograph, one JPEG frame from the photo journey.
    const PHOTO: &str = include_str!("../../../../../fixtures/wire/host-page-frame-jpeg.b64");
    const REFUSAL: &str = "Permission denied: Denied by the reviewer wall: _yi/page_open targets \
        https://walled.example, which this agent's deny_url covers.";
    const PATIENCE: Duration = Duration::from_secs(20);
    /// A report the agent wrote on the host, at a path no phone has.
    const HOST_PAGE: &str = "file:///Users/agent/work/report%20one.html";

    /// A host that opens any page but one behind its wall, and sends an address and a frame.
    #[derive(Clone)]
    pub struct Peer(pub Sender<Value>);

    impl Peer {
        fn serve(&self, stream: &UnixStream) -> Option<()> {
            let mut to = stream.try_clone().ok()?;
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                let asked: Value = serde_json::from_str(&line).ok()?;
                let (id, params) = (asked["id"].clone(), &asked["params"]);
                self.0.send(asked.clone()).ok();
                let said = match asked["method"].as_str() {
                    Some("initialize") => {
                        let hello = json!({"protocolVersion": 2, "info": {"version": "test"}});
                        vec![json!({"jsonrpc": "2.0", "id": id, "result": hello})]
                    }
                    // Desktop has put no debugger set yet, then puts one.
                    Some(FEED_GET) if params["feed"] == "debugger" => {
                        let put = json!({"feed": "debugger", "rows": []});
                        vec![
                            json!({"jsonrpc": "2.0", "id": id, "result": null}),
                            json!({"jsonrpc": "2.0", "method": FEED, "params": put}),
                        ]
                    }
                    // Desktop's language servers, the set cut; then a newer, empty set.
                    Some(FEED_GET) => {
                        let server = Row::new("server:rust").text("name", "rust-analyzer");
                        let cut = yi_types::acp_feed::row_cut(501).unwrap_or_default();
                        let set = json!({"feed": params["feed"], "rows": [server], "cut": cut});
                        let other = json!({"feed": "plugins", "rows": [server]});
                        let newer = json!({"feed": params["feed"], "rows": []});
                        vec![
                            json!({"jsonrpc": "2.0", "id": id, "result": set}),
                            json!({"jsonrpc": "2.0", "method": FEED, "params": other}),
                            json!({"jsonrpc": "2.0", "method": FEED, "params": newer}),
                        ]
                    }
                    Some(PAGE_OPEN) if params["url"] == "https://old.example/" => {
                        let error =
                            json!({"code": -32601, "message": "unknown method _yi/page_open"});
                        vec![json!({"jsonrpc": "2.0", "id": id, "error": error})]
                    }
                    Some(PAGE_OPEN) if params["url"] == "https://walled.example/" => {
                        let error = json!({"code": -32602, "message": REFUSAL});
                        vec![json!({"jsonrpc": "2.0", "id": id, "error": error})]
                    }
                    Some(PAGE_OPEN) => {
                        let note = |key: &str, value: Value| {
                            let mut note =
                                json!({"sessionId": params["sessionId"], "page": params["page"]});
                            note[key] = value;
                            json!({"jsonrpc": "2.0", "method": PAGE, "params": note})
                        };
                        let mut frame = note("data", json!(FRAME.trim()));
                        frame["params"]["seq"] = json!(1);
                        vec![
                            json!({"jsonrpc": "2.0", "id": id, "result": {}}),
                            note("url", params["url"].clone()),
                            frame,
                        ]
                    }
                    Some(READ) if params["address"] == "local://report%20one.html" => {
                        let text = json!({"text": "<p>on the host</p>"});
                        vec![json!({"jsonrpc": "2.0", "id": id, "result": text})]
                    }
                    // Two plugins Yi is writing under the session's `panes/`: one whole, one
                    // with its script not saved yet.
                    Some(READ) if params["address"] == "local://panes/" => {
                        let text = json!({"text": "half/\nqueue-depth/"});
                        vec![json!({"jsonrpc": "2.0", "id": id, "result": text})]
                    }
                    Some(READ)
                        if params["address"] == "local://panes/queue-depth/plugin.json"
                            || params["address"] == "local://panes/half/plugin.json" =>
                    {
                        let text = json!({"text": "{\"name\": \"queue-depth\"}"});
                        vec![json!({"jsonrpc": "2.0", "id": id, "result": text})]
                    }
                    Some(READ) if params["address"] == "local://panes/queue-depth/pane.js" => {
                        let text = json!({"text": "module.exports = {};"});
                        vec![json!({"jsonrpc": "2.0", "id": id, "result": text})]
                    }
                    // The host's own words for an address its read does not serve.
                    Some(READ) => {
                        let at = params["address"].as_str().unwrap_or_default();
                        let why = format!(
                            "{at}: external scheme file is a tool call under permission, not a free read"
                        );
                        vec![
                            json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32602, "message": why}}),
                        ]
                    }
                    // The frame after the first is a JPEG: a page that turned to a photograph.
                    Some(PAGE_INPUT) if params["seen"] == 1 => {
                        let photo = json!({"sessionId": params["sessionId"], "page": params["page"], "seq": 2, "data": PHOTO.trim()});
                        vec![json!({"jsonrpc": "2.0", "method": PAGE, "params": photo})]
                    }
                    // What the pinned engine answered `yi-runtime`'s pick journey, cut short.
                    Some(PAGE_INPUT) if params["input"]["kind"] == "ask" => {
                        let look = json!({"w": 200, "h": 60, "fill": "rgb(253, 236, 236)"});
                        let mut value =
                            json!({"n": 0, "name": "button#b", "now": look, "was": look});
                        if params["input"]["args"]["op"] == "field" {
                            value = json!({"field": true});
                        }
                        let result = json!({"result": {"type": "object", "value": value}});
                        let answer = json!({"id": params["input"]["id"], "result": result});
                        let note = json!({"sessionId": params["sessionId"], "page": params["page"], "answer": answer});
                        vec![json!({"jsonrpc": "2.0", "method": PAGE, "params": note})]
                    }
                    _ => Vec::new(),
                };
                for frame in said {
                    // A later set comes after the phone has drawn the first, as a put would.
                    if frame["method"] == FEED {
                        std::thread::sleep(Duration::from_millis(300));
                    }
                    writeln!(to, "{frame}").ok()?;
                }
            }
            Some(())
        }
    }

    impl Link for Peer {
        fn open(&mut self) -> Result<Stream, Down> {
            let failed = |error: std::io::Error| Down::Closed(error.to_string());
            let (ours, theirs) = UnixStream::pair().map_err(failed)?;
            let peer = self.clone();
            std::thread::spawn(move || peer.serve(&theirs));
            let (read, shut) = (
                ours.try_clone().map_err(failed)?,
                ours.try_clone().map_err(failed)?,
            );
            Ok(Stream {
                read: Box::new(read),
                write: Box::new(ours),
                close: Arc::new(move || drop(shut.shutdown(Shutdown::Both))),
            })
        }

        fn far(&self) -> Option<String> {
            Some("studio".to_owned())
        }
    }

    pub(in crate::start::far) fn until(what: &str, mut done: impl FnMut() -> bool) -> Check {
        let began = Instant::now();
        while !done() {
            if began.elapsed() > PATIENCE {
                return Err(format!("never: {what}").into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    }

    /// Dies with a far page that draws nothing, never says a frame was seen, loses a tap, hides
    /// the wall's words behind its own, or shows a too-old host's unknown method, not "update".
    #[test]
    fn a_far_page_draws_the_hosts_frame_says_it_saw_it_and_sends_a_tap_back() -> Check {
        let (host, said, (_client, sender, inbox)) = peer()?;
        host.aim(Some(ThreadId::new("s1")));
        let screen = Screen::default();
        host.show(WEB, screen.clone());
        let (tx, rx) = sync_channel(16);
        let out = sender.feed(WEB);
        std::thread::spawn(move || page_on(&host, true, out, rx).ok());
        let open = |url: &str| {
            let mut run = Run::new(web::OPEN);
            run.text = Some(url.to_owned());
            SourceCmd::Run(run)
        };
        let mut calls: Vec<Value> = Vec::new();
        let mut hears = |method: &str, of: &dyn Fn(&Value) -> bool| {
            calls.extend(said.try_iter());
            let found = calls
                .iter()
                .position(|call| call["method"] == method && of(&call["params"]));
            found.map(|at| calls.remove(at))
        };
        tx.send(SourceCmd::Resize {
            cols: 390,
            rows: 700,
        })?;
        tx.send(open("https://walled.example/"))?;
        let mut model = Model::default();
        until("the wall's refusal is the feed's failure", || {
            inbox.drain(&mut model);
            let status = model.tables.get(WEB).map(|table| table.status().clone());
            status == Some(FeedStatus::Error(REFUSAL.to_owned()))
        })?;
        tx.send(open("https://old.example/"))?;
        until("a host too old for pages says to update it", || {
            inbox.drain(&mut model);
            let status = model.tables.get(WEB).map(|table| table.status().clone());
            let older = format!("Yi on studio {}", yd_ui::states::status::OLDER);
            status == Some(FeedStatus::Error(older))
        })?;
        tx.send(open("http://127.0.0.1:3000/"))?;
        let mut asked = None;
        until("the page is opened on the host", || {
            asked = hears(PAGE_OPEN, &|params| {
                params["url"] == "http://127.0.0.1:3000/"
            });
            asked.is_some()
        })?;
        let asked = asked.unwrap_or_default();
        let number = asked["params"]["page"].clone();
        let sized = json!({"sessionId": "s1", "url": "http://127.0.0.1:3000/", "page": number, "jpeg": true, "width": 390, "height": 700, "scale": 2, "phone": true});
        assert_eq!(asked["params"], sized);
        until("the frame is drawn", || screen.size() == Some((390, 700)))?;
        let seen = json!({"sessionId": "s1", "page": number, "seen": 1});
        until("the host is told the frame was seen", || {
            hears(PAGE_INPUT, &|params| *params == seen)
                .is_some_and(|call| call.get("id").is_none())
        })?;
        assert_eq!(number, json!(1), "the web feed's own number, at every open");
        let drawn = json!({"sessionId": "s1", "page": number, "seen": 2});
        until("the JPEG frame is drawn and seen", || {
            hears(PAGE_INPUT, &|params| *params == drawn).is_some()
        })?;
        until("a page at rest says again that it is watched", || {
            hears(PAGE_INPUT, &|params| *params == drawn).is_some()
        })?;
        // The keep-alive comes a fifth of a second on: the frame is long drawn or refused by then.
        inbox.drain(&mut model);
        let row = model.tables.get(WEB).and_then(|table| table.get(0));
        let note = row.and_then(|row| row.words("note").map(str::to_owned));
        assert_eq!(note.as_deref(), Some(""), "a frame was skipped");
        for phase in [Pointer::Press, Pointer::Release] {
            let (x, y) = (195, 46);
            tx.send(SourceCmd::Screen(ScreenInput::Pointer { phase, x, y }))?;
        }
        tx.send(SourceCmd::Screen(ScreenInput::Wheel { dx: 0, dy: -120 }))?;
        let tap = json!({"kind": "tap", "x": 195, "y": 46});
        until("the tap reaches the host", || {
            hears(PAGE_INPUT, &|params| params["input"] == tap).is_some()
        })?;
        until(
            "the page's row says a tapped field wants the keyboard",
            || {
                inbox.drain(&mut model);
                let row = model.tables.get(WEB).and_then(|table| table.get(0));
                row.and_then(|row| row.words("typing")) == Some("yes")
            },
        )?;
        let scroll = json!({"kind": "scroll", "x": 195, "y": 46, "dx": 0, "dy": 120});
        until("the scroll reaches the host", || {
            hears(PAGE_INPUT, &|params| params["input"] == scroll).is_some()
        })?;
        let mut at = Run::new(design::AT);
        at.text = Some("195,46".to_owned());
        tx.send(SourceCmd::Run(at))?;
        let asked = json!({"op": "at", "x": 195, "y": 46});
        until("a pick reaches the host as data", || {
            hears(PAGE_INPUT, &|params| params["input"]["args"] == asked).is_some()
        })?;
        until("the element the host found is the page's row", || {
            inbox.drain(&mut model);
            let rows = model.tables.get(WEB);
            let element = rows.and_then(|table| table.find(&RowId::new(design::ELEMENT)));
            element.and_then(|row| row.words("name")) == Some("button#b")
        })?;
        drop(tx);
        until("the page is closed on the host when its pane goes", || {
            hears(PAGE_CLOSE, &|params| params["page"] == number).is_some()
        })?;
        Ok(())
    }

    /// A host that answers only what [`Peer`] answers, what it was asked, and the app's inbox.
    pub(in crate::start::far) type Peered = (
        Host,
        std::sync::mpsc::Receiver<Value>,
        (Client, yd_core::inbox::Sender, yd_core::inbox::Inbox),
    );

    pub(in crate::start::far) fn peer() -> Result<Peered, Box<dyn std::error::Error>> {
        let (heard, said) = channel();
        let (sender, inbox) = inbox(|| {});
        let config = Config {
            link: Box::new(Peer(heard)),
            poll: None,
            client: "test",
        };
        let client = Client::spawn(config, sender.clone(), yd_sources::server::clock())?;
        let host = Host::new(client.asker(), "studio".to_owned());
        Ok((host, said, (client, sender, inbox)))
    }

    /// Dies with a page file named with a space or `#` never found, a file a byte past the cap
    /// sent for the host to refuse, or a host report asked by a `file://` address its read refuses.
    #[test]
    fn a_page_file_is_read_by_its_escaped_address_up_to_the_hosts_cap() -> Check {
        let (host, said, _client) = peer()?;
        let session = ThreadId::new("s1");
        let asked = |url: &str| asked(&host, &session, url);
        let target = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        let dir = target.join(format!("yi-phone-pages-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("a b#1.html"), "<p>héllo</p>")?;
        let named = asked(&format!("file://{}/a%20b%231.html?v=2", dir.display()))?;
        assert_eq!(named, json!({"html": "<p>héllo</p>"}));
        assert_eq!(
            asked("https://example.com/a%20b")?["url"],
            "https://example.com/a%20b"
        );
        host.root("/Users/agent/work".into());
        assert_eq!(asked(HOST_PAGE)?, json!({"html": "<p>on the host</p>"}));
        let outside = asked("file:///Users/agent/notes.html").map_err(|why| why.to_string());
        assert!(
            outside
                .as_ref()
                .is_err_and(|why| why.contains("outside the session's folder")),
            "{outside:?}"
        );
        let read = said.try_iter().find(|call| call["method"] == READ);
        assert_eq!(
            read.map(|call| call["params"]["sessionId"].clone()),
            Some(json!("s1"))
        );

        let whole = format!("file://{}/whole.html", dir.display());
        std::fs::write(dir.join("whole.html"), "a".repeat(MAX_HTML))?;
        assert_eq!(
            asked(&whole)?["html"].as_str().map(str::len),
            Some(MAX_HTML)
        );
        std::fs::write(dir.join("whole.html"), "a".repeat(MAX_HTML + 1))?;
        let refused = asked(&whole).map_err(|why| why.to_string());
        assert_eq!(
            refused,
            Err(format!("the page is over {MAX_HTML} bytes (MAX_HTML)"))
        );
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
    /// Dies when an iPhone's pages get a desktop's layout, or an iPad's a phone's.
    #[test]
    fn a_page_is_told_iphone_by_the_devices_model_alone() {
        // `uname -m` on an iPhone 14 Pro Max, an iPad Pro and a Mac.
        assert!(modelled(b"iPhone15,3", None));
        assert!(!modelled(b"iPad16,3", None));
        assert!(!modelled(b"arm64", None));
        assert!(modelled(b"arm64", Some("iPhone18,1")), "a simulated iPhone");
        assert!(!modelled(b"arm64", Some("iPad16,3")), "a simulated iPad");
    }
}
