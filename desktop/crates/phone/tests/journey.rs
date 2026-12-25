//! The phone against a real `yi relay` and `yi serve --relay` on this machine: paired through
//! Add a host, then prompted. Ignored but for `just phone-journey`: the gate builds no `yi`.

use std::error::Error;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rune::credentials::Credentials;
use rune::{Env, Key, KeyEvent, Runtime, TextEdit};
use yd_core::command::table::{Route, Run as Ran};
use yd_core::kind::Kind;
use yd_core::model::Model;
use yd_core::msg::Msg;
use yd_core::reduce::drafts::{Draft, DraftId};
use yd_core::reduce::langs::Help;
use yd_core::reduce::searches::Finder;
use yd_core::reduce::state::Link;
use yd_core::reduce::step::commands::{ALLOW, NEW};
use yd_core::reduce::threads::Run;
use yd_core::settings::schema::SettingValue;
use yd_core::wire::event::Down;
use yd_panes::thread_list;
use yd_ui::grid_view::view::open_file;
use yd_ui::win::{Win, dispatch};
use yi_phone::hosts::{self, Screen, State};
use yi_phone::root::{init, poll, view};

type Check = Result<(), Box<dyn Error>>;

const SIZE: (f32, f32) = (390.0, 844.0);
const INSETS: [f32; 4] = [59.0, 0.0, 34.0, 0.0];
const PATIENCE: Duration = Duration::from_secs(30);
const PROMPT: &str = "run the command";
/// Replies for a worker fed a cassette: a bash call, which asks first under `--confirm`, then
/// the turn's last words.
const CASSETTE: &str = include_str!("../../../tests/journeys/daily/cassette.jsonl");
static NEXT: AtomicU32 = AtomicU32::new(0);

struct Reaped(Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

fn yi() -> PathBuf {
    let built = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target/debug/yi");
    std::env::var_os("YI_BIN").map_or(built, PathBuf::from)
}

#[expect(
    clippy::disallowed_methods,
    reason = "the journey is the shipped yi binary; it is started nowhere else in this crate"
)]
fn command(home: &Path) -> Command {
    let mut command = Command::new(yi());
    command.env("HOME", home);
    // A busy machine refuses a session by its live load; the journey is not about admission.
    command.env(yi_types::HOST_SAMPLE_VAR, "cpus=8 load=200");
    for (_, key) in yi_types::PROVIDER_KEY_VARS {
        command.env_remove(key);
    }
    command
}

fn run(home: &Path, words: &[&str]) -> Result<String, Box<dyn Error>> {
    let out = command(home).args(words).output()?;
    let said = [out.stdout, out.stderr].concat();
    let said = String::from_utf8_lossy(&said).into_owned();
    if !out.status.success() {
        return Err(format!("yi {}: {said}", words.join(" ")).into());
    }
    Ok(said)
}

/// A relay and a daemon that waits at it, each a real `yi` process with its own home.
struct Host {
    home: PathBuf,
    relay: String,
    socket: String,
    sessions: PathBuf,
    _relay: Reaped,
    _daemon: Reaped,
    /// Last, so the folder goes once both processes are reaped.
    _scratch: Scratch,
}

/// The journey's folder under `/tmp`, removed when the journey ends, passed or failed.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

impl Host {
    fn start() -> Result<Self, Box<dyn Error>> {
        Self::with("{}")
    }

    /// A host whose settings also hold `lsp`, its language servers.
    fn with(lsp: &str) -> Result<Self, Box<dyn Error>> {
        // Short: the daemon's socket path has 104 bytes.
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from(format!("/tmp/yp{}-{n}", std::process::id()));
        let _fresh = std::fs::remove_dir_all(&dir);
        let scratch = Scratch(dir.clone());
        let home = dir.join("home");
        std::fs::create_dir_all(home.join(".yi"))?;
        std::fs::create_dir_all(dir.join("project"))?;
        let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        let relay = format!("127.0.0.1:{port}");
        let config = format!(r#"{{"relay": {{"url": "{relay}"}}, "lsp": {lsp}}}"#);
        std::fs::write(home.join(".yi/config.json"), config)?;
        let quiet = |command: &mut Command| {
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        };
        let relayed = Reaped(quiet(command(&home).args(["relay", &relay]))?);
        let (socket, sessions) = (dir.join("yi.sock"), dir.join("sessions"));
        let socket = socket.display().to_string();
        let mut serve = command(&home);
        serve.args(["serve", "--socket", &socket, "--session-dir"]);
        serve.arg(&sessions);
        serve.args(["--model", "faux/faux-1", "--confirm", "--relay"]);
        let daemon = Reaped(quiet(&mut serve)?);
        let host = Self {
            home,
            relay,
            socket,
            sessions,
            _relay: relayed,
            _daemon: daemon,
            _scratch: scratch,
        };
        let began = Instant::now();
        loop {
            let status = host.daemon(&["status"]).unwrap_or_default();
            if status.contains("relay: waiting at") {
                return Ok(host);
            }
            if began.elapsed() > PATIENCE {
                return Err(format!("the daemon never reached the relay: {status}").into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn daemon(&self, words: &[&str]) -> Result<String, Box<dyn Error>> {
        let all = [&["daemon"], words, &["--socket", &self.socket]].concat();
        run(&self.home, &all)
    }

    /// A fresh code, as the host shows it. A code works once, so each pairing asks again.
    fn code(&self) -> Result<String, Box<dyn Error>> {
        let shown = self.daemon(&["pair", "code"])?;
        let code = shown.split_whitespace().nth(2).ok_or("no code shown")?;
        Ok(code.to_owned())
    }

    fn project(&self) -> String {
        let project = self.home.with_file_name("project");
        project.display().to_string()
    }

    /// Swaps the project's worker for one whose every turn makes a bash call and so waits on
    /// its ask: `yi serve` takes no cassette itself, so the worker is `yi acp` handed one.
    fn hold_turns(&self, turns: usize) -> Check {
        let dir = self.home.with_file_name("worker");
        std::fs::create_dir_all(&dir)?;
        let turn: Vec<&str> = CASSETTE.lines().take(2).collect();
        let cassette = dir.join("cassette.jsonl");
        std::fs::write(&cassette, format!("{}\n", turn.join("\n")).repeat(turns))?;
        let script = format!(
            "#!/bin/sh\nexec '{}' \"$@\" --faux '{}'\n",
            yi().display(),
            cassette.display()
        );
        let worker = dir.join("worker.sh");
        std::fs::write(&worker, script)?;
        std::fs::set_permissions(&worker, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        let (worker, project) = (worker.display().to_string(), self.project());
        let words = [
            "worker",
            "replace",
            "--socket",
            &self.socket,
            "--cwd",
            &project,
            "--binary",
            &worker,
        ];
        run(&self.home, &words)?;
        Ok(())
    }

    /// How many of the user's messages the host's session files hold.
    fn user_messages(&self) -> Result<usize, Box<dyn Error>> {
        let mut count = 0;
        let mut dirs = vec![self.sessions.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir)?.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|ext| ext == "jsonl") {
                    let text = std::fs::read_to_string(&path)?;
                    let rows = text
                        .lines()
                        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok());
                    count += rows.filter(|row| row["message"]["role"] == "user").count();
                }
            }
        }
        Ok(count)
    }
}

/// A TCP hop in front of the relay that can drop every connection through it: the network
/// going away under the phone.
struct Hop {
    at: String,
    live: Arc<Mutex<Vec<TcpStream>>>,
}

impl Hop {
    fn start(relay: &str) -> Result<Self, Box<dyn Error>> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let at = listener.local_addr()?.to_string();
        let live = Arc::new(Mutex::new(Vec::new()));
        let (held, relay) = (Arc::clone(&live), relay.to_owned());
        std::thread::spawn(move || {
            for near in listener.incoming().flatten() {
                let Ok(far) = TcpStream::connect(&relay) else {
                    continue;
                };
                let pairs = [
                    (near.try_clone(), far.try_clone()),
                    (far.try_clone(), near.try_clone()),
                ];
                if let Ok(mut held) = held.lock() {
                    held.extend([near, far]);
                }
                for (from, to) in pairs {
                    let (Ok(mut from), Ok(mut to)) = (from, to) else {
                        continue;
                    };
                    std::thread::spawn(move || {
                        let mut chunk = [0u8; 16 * 1024];
                        while let Ok(n @ 1..) = from.read(&mut chunk) {
                            if to.write_all(chunk.get(..n).unwrap_or_default()).is_err() {
                                break;
                            }
                        }
                        to.shutdown(Shutdown::Both).ok();
                    });
                }
            }
        });
        Ok(Self { at, live })
    }

    fn cut(&self) {
        if let Ok(mut live) = self.live.lock() {
            for stream in live.drain(..) {
                stream.shutdown(Shutdown::Both).ok();
            }
        }
    }
}

/// The file of the project a journey types into.
const FILE: &str = "limit.rs";

fn draft(model: &Model) -> Option<&Draft> {
    model.wire.drafts.get(&file_id(model)?)
}

fn help(model: &Model) -> Option<&Help> {
    model.wire.langs.get(&file_id(model)?)
}

fn file_id(model: &Model) -> Option<DraftId> {
    let thread = model.wire.threads.values().next()?;
    Some(DraftId {
        thread: thread.id.clone(),
        path: format!("{}/{FILE}", thread.cwd),
    })
}

struct Phone {
    runtime: Runtime<Win>,
}

impl Phone {
    /// The app as first run: no host, its own Keychain, and `dir` as its folder.
    fn first_run(dir: &Path) -> Self {
        let mut runtime = Runtime::new(init(), view, SIZE, Env::new(true, 3.0));
        runtime.poll = Some(poll);
        runtime.set_safe_area(INSETS);
        let (kept, cache) = (dir.join("kept"), dir.join("cache"));
        runtime.update(|win, _| {
            hosts::begin(
                win,
                kept,
                Some(cache),
                Credentials::memory(),
                Arc::new(|| {}),
            );
        });
        // No face can answer here, so the lock is off, as a person may set it.
        runtime.update(|win, _| {
            if let Ok(mut hub) = win.hub.try_borrow_mut() {
                let mut rows = hub.model.settings.rows.iter_mut();
                if let Some(lock) = rows.find(|row| row.key.as_str() == "phone.lock") {
                    lock.value = Some(SettingValue::Flag(false));
                }
            }
        });
        let mut phone = Self { runtime };
        phone.frame();
        phone
    }

    fn frame(&mut self) {
        self.runtime.update(|_, _| {});
        self.runtime.frame(1.0 / 60.0);
    }

    fn hosts(&self) -> Result<&State, &'static str> {
        let held = self.runtime.state.local.get::<State>(None);
        held.ok_or("the window holds no hosts")
    }

    fn until(&mut self, what: &str, done: impl Fn(&Win, &Model) -> bool) -> Check {
        let began = Instant::now();
        loop {
            self.frame();
            if done(
                &self.runtime.state,
                &self.runtime.state.hub.try_borrow()?.model,
            ) {
                self.frame();
                return Ok(());
            }
            if began.elapsed() > PATIENCE {
                let said = self.hosts().ok().and_then(|state| state.said.clone());
                let link = format!("{:?}", self.runtime.state.hub.try_borrow()?.model.wire.link);
                return Err(format!("never: {what} (said {said:?}, link {link})").into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn rect(&self, end: &str) -> Result<[f32; 4], Box<dyn Error>> {
        let shown = self.runtime.elements();
        let mut found = shown.iter().filter(|e| !e.exiting);
        let found = found.find(|e| e.key.as_deref().is_some_and(|key| key.ends_with(end)));
        Ok(found.ok_or_else(|| format!("nothing keyed …{end}"))?.rect)
    }

    fn press(&mut self, end: &str) -> Check {
        let [x, y, w, h] = self.rect(end)?;
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        self.runtime.pointer_down(x, y);
        self.runtime.pointer_up(x, y);
        self.frame();
        Ok(())
    }

    /// Scrolls to a language help key of the row over the keyboard, and presses it.
    fn help_key(&mut self, part: &str) -> Check {
        let shown = self.runtime.elements();
        let mut rows = shown.iter().filter_map(|e| e.key.as_deref());
        let row = rows.find(|key| key.ends_with(".keys")).ok_or("no keys")?;
        let (row, key) = (row.to_owned(), format!("{row}.{part}"));
        self.runtime
            .update(move |_, tx| tx.scroll_center_in(row, key));
        self.settle();
        self.press(&format!(".keys.{part}"))
    }

    /// Half a second of frames: a thing that has just come up takes a press once it is drawn.
    fn settle(&mut self) {
        for _ in 0..30 {
            self.frame();
        }
    }

    fn typed(&mut self, field: &str, words: &str) -> Check {
        self.press(field)?;
        self.runtime.key(KeyEvent::from(Key::Text(words.into())));
        self.frame();
        Ok(())
    }

    /// Types `code` on Add a host with `relay` as the address, and presses Pair.
    fn pair(&mut self, relay: &str, code: &str) -> Check {
        let relay = TextEdit::new(relay);
        self.runtime.update(|win, _| {
            win.edits.insert(hosts::RELAY_FIELD, relay);
        });
        self.frame();
        self.typed("phone.hosts.code", code)?;
        self.press("phone.hosts.pair")
    }

    /// Clears the code typed before, then [`Phone::pair`].
    fn retyped(&mut self, relay: &str, code: &str) -> Check {
        self.runtime.update(|win, _| {
            win.edits.remove(&hosts::CODE);
        });
        self.pair(relay, code)
    }

    /// What the Add a host screen says once the pairing in flight has ended.
    fn refusal(&mut self) -> Result<String, Box<dyn Error>> {
        self.until("the pairing ends", |win, _| {
            let state = win.local.get::<State>(None);
            state.is_some_and(|state| state.said.is_some() || state.screen == Screen::Off)
        })?;
        self.rect("phone.hosts.said")?;
        Ok(self.hosts()?.said.clone().unwrap_or_default())
    }

    fn joined(&mut self) -> Check {
        self.until("the host answers", |win, model| {
            let off = win.local.get::<State>(None).map(|state| state.screen);
            off == Some(Screen::Off) && matches!(model.wire.link, Link::Up { .. })
        })
    }

    /// A session in the host's project, opened from the thread list, and one prompt sent and
    /// answered.
    fn prompted_once(&mut self, project: &str) -> Check {
        let place = thread_list::thing(Kind::Place, project).ok_or("no place")?;
        let new = Ran::new(NEW).on(place);
        dispatch(&mut self.runtime.state, Msg::Command(Route::Wire, new));
        self.until("the session is listed", |_, model| {
            !model.wire.threads.is_empty()
        })?;
        self.listed()?;
        self.sent()?;
        self.ended()
    }

    /// Opens [`FILE`] of the shown session, as a tap on its name does.
    fn opened(&mut self) -> Check {
        let file = format!("yi://file/{FILE}").parse()?;
        self.runtime.update(move |win, tx| open_file(win, tx, file));
        self.until("the file may be typed into", |_, model| {
            draft(model).is_some_and(Draft::writable)
        })
    }

    /// Goes back, from a session or New chat, until the thread list's `end` is shown.
    fn back_to(&mut self, end: &str) -> Check {
        for _ in 0..240 {
            if self.rect(end).is_ok() {
                return Ok(());
            }
            for back in ["narrow.back", "phone.back"] {
                if self.rect(back).is_ok() {
                    self.press(back)?;
                }
            }
            self.frame();
        }
        Err(format!("no way back to …{end}").into())
    }

    fn listed(&mut self) -> Check {
        self.back_to(".sidebar-row")?;
        self.press(".sidebar-row")
    }

    fn sent(&mut self) -> Check {
        self.typed(".composer.input", PROMPT)?;
        self.press(".composer.send")
    }

    fn waits(&mut self) -> Check {
        self.until("the ask arrives", |_, model| {
            let needs = |thread: &yd_core::reduce::threads::Thread| thread.state == Run::NeedsYou;
            model.wire.asks.len() == 1 && model.wire.threads.values().any(needs)
        })?;
        // The card takes its room over the frames after it arrives.
        for _ in 0..240 {
            let [_, y, _, h] = self.rect(".composer")?;
            if y + h <= SIZE.1 - INSETS[2] {
                return Ok(());
            }
            self.frame();
        }
        Err("the composer never came back above the home bar".into())
    }

    fn allowed(&mut self) -> Check {
        self.press(&format!(".{}", ALLOW.0))?;
        self.ended()
    }

    fn ended(&mut self) -> Check {
        self.until("the turn ends", |_, model| {
            let ended = |thread: &yd_core::reduce::threads::Thread| {
                matches!(thread.state, Run::Idle { stop: Some(_) })
            };
            model.wire.asks.is_empty() && model.wire.threads.values().any(ended)
        })
    }
}

#[test]
#[ignore = "journey: needs a built yi; run `just phone-journey` in desktop/"]
fn a_phone_pairs_with_a_real_host_prompts_it_and_is_refused_in_its_words() -> Check {
    let host = Host::start()?;
    let dir = host.home.with_file_name("phone");
    let mut phone = Phone::first_run(&dir);
    assert_eq!(
        phone.hosts()?.screen,
        Screen::Add,
        "a first run asks for a host"
    );

    // A code under another tag names a relay id no host waits under: only the relay can refuse.
    let code = host.code()?;
    let nobody = format!(
        "the relay at {} refused: no host is waiting under this id",
        host.relay
    );
    let far = if code.starts_with('0') { "1" } else { "0" };
    let far = format!("{far}{}", code.get(1..).ok_or("no code")?);
    phone.pair(&host.relay, &far)?;
    assert_eq!(phone.refusal()?, nobody, "a code under another tag");

    // A wrong secret under the right tag reaches the host, which counts it and says so.
    let wrong = if code.ends_with('0') { "1" } else { "0" };
    let wrong = format!("{}{wrong}", code.get(..code.len() - 1).ok_or("no code")?);
    phone.retyped(&host.relay, &wrong)?;
    assert_eq!(
        phone.refusal()?,
        "the code did not match; 2 tries left",
        "a wrong secret"
    );

    // The right one still pairs: two tries are left. The host is back at the relay in a moment.
    let began = Instant::now();
    loop {
        phone.retyped(&host.relay, &code)?;
        phone.until("the pairing ends", |win, _| {
            let state = win.local.get::<State>(None);
            state.is_some_and(|state| state.said.is_some() || state.screen == Screen::Off)
        })?;
        match phone.hosts()?.said.clone() {
            None => break,
            Some(said) if said == nobody && began.elapsed() < PATIENCE => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Some(said) => return Err(format!("the right code was refused: {said}").into()),
        }
    }
    phone.joined()?;
    let name = phone.hosts()?.joined.clone().ok_or("joined to no host")?;
    let saved = hosts::load(&dir.join("kept"));
    assert_eq!(saved.len(), 1, "the host is saved: {saved:?}");
    assert_eq!(
        saved.first().map(|host| host.name.clone()),
        Some(name.clone())
    );
    phone.prompted_once(&host.project())?;
    assert_eq!(host.user_messages()?, 1, "the prompt reached the host once");

    // The same code a second time, from another phone: the host left that id when it was used.
    let mut second = Phone::first_run(&host.home.with_file_name("second"));
    second.pair(&host.relay, &code)?;
    assert_eq!(second.refusal()?, nobody, "a used code");

    // Unpaired on the host, the phone's key is refused by the host itself, by name.
    let paired = std::fs::read_to_string(host.home.join(".yi/paired.json"))?;
    let paired: serde_json::Value = serde_json::from_str(&paired)?;
    let clients = paired["clients"].as_object().ok_or("no clients")?;
    let me = clients.keys().next().ok_or("nothing is paired")?;
    assert!(me.starts_with("phone-"), "the phone paired as {me}");
    host.daemon(&["unpair", me])?;
    phone.back_to("phone.hosts.open")?;
    phone.press("phone.hosts.open")?;
    phone.press(&format!("phone.hosts.row.{name}"))?;
    let refused = format!(
        "this device is not paired with {name}; run `yi host pair` with a fresh code from the host"
    );
    phone.until("the host refuses the key", |_, model| {
        matches!(&model.wire.link, Link::Down { why: Down::Closed(said), .. } if *said == refused)
    })?;
    // The host's words name a laptop's command; under them the phone says what it can do.
    phone.press("phone.hosts.back")?;
    phone.rect(&format!("phone.hosts.again.{name}"))?;
    Ok(())
}

#[test]
#[ignore = "journey: needs a built yi; run `just phone-journey` in desktop/"]
/// Twenty cuts on one address pass the relay's limit of 16 connections an address, so a
/// connection a reconnect left open would be refused before the last round.
fn a_cut_while_a_turn_waits_brings_its_ask_back_and_allow_still_ends_it_twenty_times() -> Check {
    let host = Host::start()?;
    let hop = Hop::start(&host.relay)?;
    let mut phone = Phone::first_run(&host.home.with_file_name("phone"));
    phone.pair(&hop.at, &host.code()?)?;
    phone.joined()?;
    phone.prompted_once(&host.project())?;
    host.hold_turns(20)?;
    for round in 1..=20 {
        phone.sent()?;
        phone.waits()?;
        // The turn is held open by its ask: the prompt is with the host and unanswered.
        let before = match &phone.runtime.state.hub.try_borrow()?.model.wire.link {
            Link::Up { since, .. } => *since,
            down => return Err(format!("round {round}: not connected: {down:?}").into()),
        };
        hop.cut();
        phone.until(
            "the phone is back",
            |_, model| matches!(&model.wire.link, Link::Up { since, .. } if *since != before),
        )?;
        phone.waits()?;
        phone.allowed()?;
        assert_eq!(host.user_messages()?, round + 1, "after cut {round}");
    }
    Ok(())
}

/// Dies with words typed on one phone lost with it, hidden from the next one, or saved over a file
/// that changed under them.
#[test]
#[ignore = "journey: needs a built yi; run `just phone-journey` in desktop/"]
fn words_typed_on_a_phone_that_dies_wait_on_the_next_and_never_overwrite() -> Check {
    let host = Host::start()?;
    let file = PathBuf::from(host.project()).join(FILE);
    std::fs::write(&file, "// 日本\nlet limit = 20;\n")?;
    let mut phone = Phone::first_run(&host.home.with_file_name("phone"));
    phone.pair(&host.relay, &host.code()?)?;
    phone.joined()?;
    phone.prompted_once(&host.project())?;
    phone.opened()?;
    phone.press(".begin")?;
    phone.until("the keyboard is up", |win, _| {
        win.edits.values().any(|edit| edit.focused)
    })?;
    phone.runtime.key(KeyEvent::from(Key::Text("mine ".into())));
    phone.until("the host keeps the words", |_, model| {
        draft(model).is_some_and(|draft| draft.dirty() && draft.safe())
    })?;
    let typed = draft(&phone.runtime.state.hub.try_borrow()?.model)
        .map(|draft| draft.text.clone())
        .ok_or("no draft")?;
    assert!(typed.contains("mine "));
    drop(phone);

    let mut next = Phone::first_run(&host.home.with_file_name("next"));
    next.pair(&host.relay, &host.code()?)?;
    next.joined()?;
    next.until("the session is listed", |_, model| {
        !model.wire.threads.is_empty()
    })?;
    next.listed()?;
    next.opened()?;
    next.until("the words are there", |_, model| {
        draft(model).is_some_and(|draft| draft.dirty() && draft.text == typed)
    })?;
    let theirs = "let limit = 25;\n";
    std::fs::write(&file, theirs)?;
    next.until("the changed file is told", |_, model| {
        draft(model).is_some_and(|draft| draft.clash().is_some())
    })?;
    next.press(".save")?;
    for _ in 0..60 {
        next.frame();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(std::fs::read_to_string(&file)?, theirs, "never overwritten");
    next.press(".keep")?;
    next.until("the clash is settled", |_, model| {
        draft(model).is_some_and(|draft| draft.clash().is_none())
    })?;
    next.press(".save")?;
    next.until("the save is told", |_, model| {
        draft(model).is_some_and(|draft| !draft.dirty())
    })?;
    assert_eq!(std::fs::read_to_string(&file)?, typed);
    Ok(())
}

/// Dies with a phone that puts a completion in the wrong place after a letter of two bytes, or whose
/// keys for the outline, a rename and a definition do nothing.
#[test]
#[ignore = "journey: needs a built yi; run `just phone-journey` in desktop/"]
fn language_help_is_in_reach_above_the_phones_keyboard() -> Check {
    let fake = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../crates/lsp/tests/fixtures/fake/"
    );
    let script = std::env::temp_dir().join(format!("yp-lsp-{}.json", std::process::id()));
    let says = r#"{"initialize": [{"result": {"capabilities": {"textDocumentSync": 1,
        "completionProvider": {"triggerCharacters": ["."]}, "documentSymbolProvider": true,
        "renameProvider": true, "definitionProvider": true}}}],
        "textDocument/completion": [{"result": [{"label": "último"}, {"label": "take"}]}],
        "textDocument/documentSymbol": [{"result": [{"name": "日本", "kind": 12,
            "range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 5}},
            "selectionRange": {"start": {"line": 1, "character": 3},
                "end": {"line": 1, "character": 5}}}]}],
        "textDocument/rename": [{"result": {"changes": {"$ROOT/limit.rs": [{"newText": "né",
            "range": {"start": {"line": 1, "character": 3}, "end": {"line": 1, "character": 5}}}]}}}],
        "textDocument/definition": [{"result": [{"uri": "$ROOT/limit.rs",
            "range": {"start": {"line": 0, "character": 2}, "end": {"line": 0, "character": 8}}}]}]}"#;
    std::fs::write(&script, says)?;
    let servers = format!(
        r#"{{"servers": [{{"name": "fake", "language": "Rust", "id": "rust", "extensions": ["rs"],
            "program": "python3", "args": ["{fake}server.py", "{}"]}}]}}"#,
        script.display()
    );
    let host = Host::with(&servers)?;
    let file = PathBuf::from(host.project()).join(FILE);
    std::fs::write(&file, "\n// 日本\n")?;
    let mut phone = Phone::first_run(&host.home.with_file_name("phone"));
    phone.pair(&host.relay, &host.code()?)?;
    phone.joined()?;
    phone.prompted_once(&host.project())?;
    phone.opened()?;
    phone.press(".begin")?;
    phone.until("the keyboard is up", |win, _| {
        win.edits.values().any(|edit| edit.focused)
    })?;
    phone.until("the server is found", |_, model| {
        help(model).is_some_and(|help| !help.state().is_empty())
    })?;
    for key in ["é", "."] {
        phone.runtime.key(KeyEvent::from(Key::Text(key.into())));
        phone.frame();
    }
    phone.until("the completions come", |_, model| {
        help(model).is_some_and(|help| help.offer().is_some())
    })?;
    phone.press(".keys.offer-1")?;
    phone.until("the word is put in", |_, model| {
        draft(model).is_some_and(|draft| draft.text.starts_with("é.último"))
    })?;
    phone.press(".save")?;
    phone.until("the save is told", |_, model| {
        draft(model).is_some_and(|draft| !draft.dirty())
    })?;
    assert_eq!(std::fs::read_to_string(&file)?, "é.último\n// 日本\n");

    let caret = |win: &Win| {
        let edit = win.edits.values().find(|edit| edit.text.contains("último"));
        edit.map(|edit| edit.focus)
    };
    phone.help_key("outline")?;
    phone.until("the outline comes", |_, model| {
        help(model).is_some_and(|help| help.finding().is_some())
    })?;
    phone.settle();
    phone.press(".found.0")?;
    let symbol = "é.último\n// ".len();
    phone.until("the symbol is gone to", |win, _| caret(win) == Some(symbol))?;
    phone.help_key("rename")?;
    phone.settle();
    phone.typed(".help.field", "né")?;
    phone.press(".help.rename")?;
    phone.until("the name is changed", |_, model| {
        draft(model).is_some_and(|draft| draft.text == "é.último\n// né\n")
    })?;
    phone.help_key("define")?;
    phone.until("the definition is gone to", |win, _| {
        caret(win) == Some("é.".len())
    })?;
    std::fs::remove_file(&script)?;
    Ok(())
}

/// Dies with a phone that cannot find a word in the host's folder, replaces the line it was told
/// to leave, or cannot put the files back as they were.
#[test]
#[ignore = "journey: needs a built yi; run `just phone-journey` in desktop/"]
fn a_word_found_from_the_phone_is_replaced_but_for_a_line_and_put_back() -> Check {
    let host = Host::start()?;
    let file = PathBuf::from(host.project()).join(FILE);
    let (before, after) = (
        "// 日本 limit\nlet limit = 20;\nuse(limit);\n",
        "// 日本 limit\nlet cap = 20;\nuse(cap);\n",
    );
    std::fs::write(&file, before)?;
    let mut phone = Phone::first_run(&host.home.with_file_name("phone"));
    phone.pair(&host.relay, &host.code()?)?;
    phone.joined()?;
    phone.prompted_once(&host.project())?;
    phone.press("narrow.bar.all")?;
    phone.press("narrow.all.search")?;
    phone.until("the Search panel is up", |win, _| {
        win.edits.keys().any(|(_, name)| *name == "find")
    })?;
    phone.typed(".find", "limit")?;
    phone.typed(".replace", "cap")?;
    phone.until("the lines are found", |_, model| found(model) == (3, 3))?;
    phone.press(".hit.limit.rs:1.tick")?;
    phone.until("the first is left out", |_, model| found(model) == (2, 3))?;
    phone.press(".replace.press")?;
    phone.until("the replacement is told", |_, model| {
        finder(model).is_some_and(|finder| finder.can_undo())
    })?;
    assert_eq!(std::fs::read_to_string(&file)?, after);
    phone.frame();
    phone.press(".undo")?;
    phone.until("the undo is told", |_, model| {
        finder(model).is_some_and(|finder| !finder.can_undo())
    })?;
    assert_eq!(std::fs::read_to_string(&file)?, before);
    Ok(())
}

fn finder(model: &Model) -> Option<&Finder> {
    let thread = model.wire.threads.values().next()?;
    model.wire.searches.get(&thread.id)
}

/// How many of the matches found are chosen, and how many were found.
fn found(model: &Model) -> (usize, usize) {
    finder(model).map_or((0, 0), |finder| {
        (finder.chosen().matches, finder.found().matches)
    })
}
