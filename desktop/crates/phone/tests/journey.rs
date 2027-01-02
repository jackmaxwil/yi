//! The phone against a real `yi relay` and `yi serve --relay` on this machine: paired through
//! Add a host, then prompted. Ignored but for `just phone-journey`: the gate builds no `yi`.

use std::error::Error;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use rune::credentials::Credentials;
use rune::{Env, Key, KeyEvent, Runtime, TextEdit, TouchPhase, Tx};
use yd_core::address::uri::Address;
use yd_core::command::by_kind::{MESSAGE_FORK, TIMELINE};
use yd_core::command::table::{Route, Run as Ran, Target};
use yd_core::feed::CHANGES;
use yd_core::kind::Kind;
use yd_core::model::Model;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::benches::{Bench, RunState};
use yd_core::reduce::commits::Uncommitted;
use yd_core::reduce::debug::{DebugState, DebugStatus};
use yd_core::reduce::drafts::{Draft, DraftId};
use yd_core::reduce::langs::Help;
use yd_core::reduce::past::Past;
use yd_core::reduce::searches::Finder;
use yd_core::reduce::state::Link;
use yd_core::reduce::step::commands::{ALLOW, NEW, STEER, message_address};
use yd_core::reduce::threads::Run;
use yd_core::row::Rows;
use yd_core::settings::schema::SettingValue;
use yd_core::wire::event::Down;
use yd_panes::{compact, thread_list};
use yd_ui::grid_view::view::open_file;
use yd_ui::win::{Win, dispatch};
use yi_phone::hosts::{self, Screen, State};
use yi_phone::root::{init, poll, view};

#[path = "journey/gaps.rs"]
mod gaps;

type Check = Result<(), Box<dyn Error>>;

const SIZE: (f32, f32) = (390.0, 844.0);
const INSETS: [f32; 4] = [59.0, 0.0, 34.0, 0.0];
/// Incident: at the 30 s the app itself then waited for one answer, a slow host failed a journey
/// whose next ask would have passed.
const PATIENCE: Duration = Duration::from_secs(120);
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
    reason = "the journey is the shipped yi binary, and git in its project; neither is started \
              anywhere else in this crate"
)]
fn started(program: &Path, home: &Path) -> Command {
    let mut command = Command::new(program);
    command.env("HOME", home);
    // A busy machine refuses a session by its live load; the journey is not about admission.
    command.env(yi_types::HOST_SAMPLE_VAR, "cpus=8 load=200");
    // Never the machine's own keychain: a secret goes to a script's file.
    let fake = "../../../crates/cli/tests/fixtures/fake_security.sh";
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join(fake);
    command.env("YI_SECURITY_CLI", fake);
    for (_, key) in yi_types::PROVIDER_KEY_VARS {
        command.env_remove(key);
    }
    command
}

fn command(home: &Path) -> Command {
    started(&yi(), home)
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

#[expect(
    clippy::disallowed_methods,
    reason = "the journey sets up and reads a repository of its own with git"
)]
fn git(dir: &Path, words: &[&str]) -> Result<String, Box<dyn Error>> {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir).args(["-c", "user.name=t"]);
    command.args(["-c", "user.email=t@example.invalid"]);
    let out = command.args(words).output()?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        return Err(format!("git {}: {said}", words.join(" ")).into());
    }
    Ok(String::from_utf8(out.stdout)?)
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
        Self::dropping(lsp, None)
    }

    /// One that also drops a chat from memory once nobody has used it for `idle` milliseconds.
    fn dropping(lsp: &str, idle: Option<&str>) -> Result<Self, Box<dyn Error>> {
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
        serve.envs(idle.map(|idle| (yi_types::IDLE_UNLOAD_VAR, idle)));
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
        let turn: Vec<&str> = CASSETTE.lines().take(2).collect();
        self.replies(&format!("{}\n", turn.join("\n")).repeat(turns))
    }

    /// Swaps the project's worker for one whose model says `cassette`, a line a reply.
    fn replies(&self, cassette: &str) -> Check {
        let dir = self.home.with_file_name("worker");
        std::fs::create_dir_all(&dir)?;
        let held = dir.join("cassette.jsonl");
        std::fs::write(&held, cassette)?;
        let cassette = held;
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

fn help(model: &Model) -> Option<&Help> {
    model.wire.langs.get(&id(model)?)
}

fn id(model: &Model) -> Option<DraftId> {
    let thread = model.wire.threads.values().next()?;
    Some(DraftId {
        thread: thread.id.clone(),
        path: format!("{}/{FILE}", thread.cwd),
    })
}

fn draft(model: &Model) -> Option<&Draft> {
    model.wire.drafts.get(&id(model)?)
}

fn past(model: &Model) -> Option<&Past> {
    Some(&model.wire.pasts.get(&id(model)?)?.past)
}

/// Where the program of the one session stands, once every part of that is read.
fn debugged(model: &Model) -> Option<&DebugState> {
    let thread = model.wire.threads.values().next()?;
    let state = &model.wire.debugs.get(&thread.id)?.view.state;
    (!state.loading).then_some(state)
}

fn paused(model: &Model, line: u64) -> bool {
    debugged(model).is_some_and(|state| {
        let first = state.frames.first();
        state.status == DebugStatus::Paused && first.is_some_and(|frame| frame.line == line)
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
        // The face check the app opens on, passed.
        phone.runtime.resolve_user_presence(Ok(())).ok();
        phone.frame();
        phone
    }

    fn frame(&mut self) {
        self.runtime.update(|_, _| {});
        self.runtime.frame(1.0 / 60.0);
    }

    /// A second of frames: what a press or an answer set moving has come to rest.
    fn settled(&mut self) {
        for _ in 0..60 {
            self.frame();
        }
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
                let model = &self.runtime.state.hub.try_borrow()?.model;
                let link = &model.wire.link;
                let debug = debugged(model).map(|state| (&state.status, &state.reason));
                let mut threads = model.wire.threads.keys();
                let refused = threads.find_map(|id| model.wire.debugs.get(id)?.refused.clone());
                return Err(format!(
                    "never: {what} (said {said:?}, link {link:?}, debugger {debug:?}, refused \
                     {refused:?})"
                )
                .into());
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
        self.settled();
        let [x, y, w, h] = self.rect(end)?;
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        self.runtime.pointer_down(x, y);
        self.runtime.pointer_up(x, y);
        self.frame();
        Ok(())
    }

    /// Lets what just appeared move into its place: until then a press lands where it was.
    fn rests(&mut self) {
        for _ in 0..60 {
            self.frame();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Holds a finger on it as long as a person does for its menu.
    fn held(&mut self, end: &str) -> Check {
        let [x, y, w, h] = self.rect(end)?;
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        self.runtime.touch(1, TouchPhase::Started, x, y, 0.0);
        for _ in 0..48 {
            self.frame();
        }
        self.runtime.touch(1, TouchPhase::Ended, x, y, 0.8);
        self.frame();
        Ok(())
    }

    /// The debugger brought to the front, and the frames its parts take to come to rest.
    fn debugger(&mut self) -> Check {
        let show = |win: &mut Win, tx: &mut Tx| compact::show(win, tx, PaneKind::Debugger);
        self.runtime.update(show);
        self.until("the server says how the debugger stands", |_, model| {
            debugged(model).is_some_and(|state| state.began > 0)
        })?;
        for _ in 0..60 {
            self.frame();
        }
        Ok(())
    }

    /// Presses a part of the debugger, dragged up to first by a finger on the lists.
    fn reached(&mut self, end: &str) -> Check {
        for _ in 0..40 {
            let ([_, y, _, h], [_, top, wide, tall]) = (self.rect(end)?, self.rect(".body")?);
            if y >= top && y + h <= top + tall {
                return self.press(end);
            }
            let (x, by) = (wide / 2.0, if y < top { 13.0 } else { -13.0 });
            let from = top + tall * if y < top { 0.2 } else { 0.8 };
            self.runtime.touch(1, TouchPhase::Started, x, from, 0.0);
            for moved in 1..=20u8 {
                let at = from + by * f32::from(moved);
                self.runtime
                    .touch(1, TouchPhase::Moved, x, at, f64::from(moved) / 60.0);
                self.frame();
            }
            let at = from + by * 20.0;
            self.runtime.touch(1, TouchPhase::Ended, x, at, 1.0);
            for _ in 0..12 {
                self.frame();
            }
        }
        Err(format!("no finger brings …{end} into sight").into())
    }

    /// Scrolls to a language help key of the row over the keyboard, and presses it.
    fn help_key(&mut self, part: &str) -> Check {
        let shown = self.runtime.elements();
        let mut rows = shown.iter().filter_map(|e| e.key.as_deref());
        let row = rows.find(|key| key.ends_with(".keys")).ok_or("no keys")?;
        let (row, key) = (row.to_owned(), format!("{row}.{part}"));
        self.runtime
            .update(move |_, tx| tx.scroll_center_in(row, key));
        self.rests();
        self.press(&format!(".keys.{part}"))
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
        self.session_opened()?;
        self.sent()?;
        self.ended()
    }

    /// The host's one session, opened from the thread list.
    fn session_opened(&mut self) -> Check {
        self.until("the session is listed", |_, model| {
            !model.wire.threads.is_empty()
        })?;
        self.listed()
    }

    /// Until the session is at rest and the person's stored messages in it are `asked`.
    fn holds(&mut self, asked: &[&str]) -> Check {
        self.until(&format!("the session holds {asked:?}"), |_, model| {
            let rest = |thread: &yd_core::reduce::threads::Thread| {
                !model.wire.busy(&thread.id) && matches!(thread.state, Run::Idle { .. })
            };
            let held = said(model).into_iter().filter(|(user, _)| *user);
            let held: Vec<String> = held.map(|(_, words)| words).collect();
            model.wire.threads.values().all(rest) && held == asked
        })
    }

    /// The words of the element whose key ends so.
    fn reads(&self, end: &str) -> Result<String, Box<dyn Error>> {
        let shown = self.runtime.elements();
        let mut found = shown.iter().filter(|e| !e.exiting);
        let found = found.find(|e| e.key.as_deref().is_some_and(|key| key.ends_with(end)));
        let found = found.ok_or_else(|| format!("nothing keyed …{end}"))?;
        Ok(found.text.as_deref().unwrap_or_default().to_owned())
    }

    /// Opens [`FILE`] of the shown session, as a tap on its name does.
    fn opened(&mut self) -> Check {
        let file = format!("yi://file/{FILE}").parse()?;
        self.runtime.update(move |win, tx| open_file(win, tx, file));
        self.until("the file may be typed into", |_, model| {
            draft(model).is_some_and(Draft::writable)
        })
    }

    /// A finger taps before the first letter of the file, and the keyboard comes up.
    fn begins(&mut self) -> Check {
        let [x, y, _, h] = self.rect(".row.L1")?;
        let (x, y, at) = (x + 1.0, y + h / 2.0, self.runtime.clock());
        self.runtime.touch(1, TouchPhase::Started, x, y, at);
        self.runtime.touch(1, TouchPhase::Ended, x, y, at + 0.05);
        self.until("the keyboard is up", |win, _| {
            win.edits.values().any(|edit| edit.focused)
        })
    }

    /// Opens [`FILE`]'s timeline and, in it, its newest change, which `title` names.
    fn change(&mut self, title: &str) -> Check {
        self.press(".menu")?;
        self.rests();
        self.press(&format!(".row.{}", TIMELINE.0))?;
        self.until("the change is read", |_, model| {
            past(model).is_some_and(|past| past.patch().is_some_and(|patch| patch.is_ok()))
        })?;
        let row = past(&self.runtime.state.hub.try_borrow()?.model)
            .and_then(|past| past.rows().first().cloned());
        let row = row.ok_or("no change listed")?;
        assert_eq!(row.title, title);
        self.press(&format!(".past.row.{}", row.id))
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
        self.says(PROMPT)
    }

    fn says(&mut self, words: &str) -> Check {
        self.typed(".composer.input", words)?;
        self.press(".composer.send")
    }

    /// What a press on the button whose key ends so puts on the clipboard.
    fn copies(&mut self, end: &str) -> Result<String, Box<dyn Error>> {
        let clipboard = rune::clipboard::memory();
        self.runtime.use_clipboard(&clipboard);
        self.press(end)?;
        Ok(clipboard.text().ok_or("an empty clipboard")?.to_string())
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
    phone.settled();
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

/// Each stored message of the one session: whether the person said it, and its words.
fn said(model: &Model) -> Vec<(bool, String)> {
    let threads = model.wire.threads.values().next();
    let messages = threads.into_iter().flat_map(|t| &t.transcript.messages);
    let read = messages.map(|message| match message.said() {
        Some(said) if message.entry.is_some() => {
            let blocks = said.blocks.into_iter();
            let words = blocks.filter_map(|block| match block {
                yd_core::reduce::said::Block::Text(words) => Some(words),
                _ => None,
            });
            (said.user, words.collect::<Vec<_>>().join("\n\n"))
        }
        _ => (false, String::new()),
    });
    read.collect()
}

/// Not all ASCII, over two lines, with Markdown the bubble draws and a copy keeps.
const TYPED: &str = "Fasse `über.rs` zusammen 🙂\nund zwar **kurz**";

#[test]
#[ignore = "journey: needs a built yi; run `just phone-journey` in desktop/"]
fn a_phone_copies_what_was_said_to_a_real_host() -> Check {
    let host = Host::start()?;
    let mut phone = Phone::first_run(&host.home.with_file_name("phone"));
    phone.pair(&host.relay, &host.code()?)?;
    phone.joined()?;
    phone.prompted_once(&host.project())?;
    phone.says(TYPED)?;
    phone.until("the second prompt is stored", |_, model| {
        said(model)
            .iter()
            .any(|(user, words)| *user && words == TYPED)
    })?;
    phone.ended()?;
    let all = said(&phone.runtime.state.hub.try_borrow()?.model);
    let at = |of: bool| {
        all.iter()
            .rposition(|(user, words)| *user == of && !words.is_empty())
    };
    let (prompt, answer) = (at(true).ok_or("no prompt")?, at(false).ok_or("no answer")?);
    assert_eq!(phone.copies(&format!(".message.{prompt}.copy"))?, TYPED);
    phone.rect(&format!(".message.{prompt}.copied"))?;
    let copied = phone.copies(&format!(".message.{answer}.copy"))?;
    assert_eq!(
        Some(copied.as_str()),
        all.get(answer).map(|(_, words)| words.as_str())
    );
    Ok(())
}

/// Two phones on one session: one edits a message while the other goes on with the chat.
#[test]
#[ignore = "journey: needs a built yi; run `just phone-journey` in desktop/"]
fn an_edited_message_takes_the_place_of_the_old_one_on_both_phones() -> Check {
    let host = Host::start()?;
    let mut one = Phone::first_run(&host.home.with_file_name("phone"));
    one.pair(&host.relay, &host.code()?)?;
    one.joined()?;
    one.prompted_once(&host.project())?;
    one.says(TYPED)?;
    one.holds(&[PROMPT, TYPED])?;
    let mut two = Phone::first_run(&host.home.with_file_name("second"));
    two.pair(&host.relay, &host.code()?)?;
    two.joined()?;
    two.session_opened()?;
    two.holds(&[PROMPT, TYPED])?;

    let at = |phone: &Phone, words: &str| -> Result<usize, Box<dyn Error>> {
        let all = said(&phone.runtime.state.hub.try_borrow()?.model);
        let at = all.iter().position(|(user, of)| *user && of == words);
        Ok(at.ok_or_else(|| format!("no {words:?} in {all:?}"))?)
    };
    let edit = at(&one, TYPED)?;
    one.press(&format!(".message.{edit}.edit"))?;
    one.settled();
    assert_eq!(one.reads(".composer.input")?, TYPED, "as it was written");
    one.runtime
        .key(KeyEvent::from(Key::Text(" und länger".into())));
    one.frame();
    two.says("weiter")?;
    two.holds(&[PROMPT, TYPED, "weiter"])?;
    one.holds(&[PROMPT, TYPED, "weiter"])?;

    let left = {
        let hub = one.runtime.state.hub.try_borrow()?;
        let threads = hub.model.wire.threads.values().next();
        let messages = &threads.ok_or("no session")?.transcript.messages;
        let left = messages.get(at(&one, "weiter")?);
        left.and_then(|message| message.entry.clone())
            .ok_or("not stored")?
    };

    // The chat went on under the edit: the first Send says so, and the next one means it.
    one.press(".composer.send")?;
    one.settled();
    let told = one.reads(".composer.unattached")?;
    assert!(told.contains("went on while you edited"), "{told}");
    let new = format!("{TYPED} und länger");
    assert_eq!(one.reads(".composer.input")?, new, "the words stay");
    one.press(".composer.send")?;
    one.holds(&[PROMPT, &new])?;
    two.holds(&[PROMPT, &new])?;
    assert_eq!(one.reads(".composer.input")?, "", "the box is empty again");
    assert_eq!(host.user_messages()?, 4, "nothing stored was deleted");

    // The branch gone back past is still in the session tree, and a tap goes back to it.
    one.says("/tree")?;
    one.settled();
    one.press(&format!(".tree.row.{left}"))?;
    one.holds(&[PROMPT, TYPED])?;
    two.holds(&[PROMPT, TYPED])?;
    assert_eq!(
        one.reads(".composer.input")?,
        "weiter",
        "what was asked there"
    );
    Ok(())
}

#[test]
#[ignore = "journey: needs a built yi; run `just phone-journey` in desktop/"]
fn a_fork_from_a_message_opens_on_the_phone_with_what_was_said_before_it() -> Check {
    let host = Host::start()?;
    let mut phone = Phone::first_run(&host.home.with_file_name("phone"));
    phone.pair(&host.relay, &host.code()?)?;
    phone.joined()?;
    phone.prompted_once(&host.project())?;
    phone.says(TYPED)?;
    phone.holds(&[PROMPT, TYPED])?;
    let to = {
        let hub = phone.runtime.state.hub.try_borrow()?;
        let thread = hub.model.wire.threads.values().next().ok_or("no session")?;
        let asked = said(&hub.model)
            .iter()
            .position(|(_, words)| words == TYPED);
        let message = asked.and_then(|at| thread.transcript.messages.get(at));
        let entry = message.and_then(|message| message.entry.as_ref());
        message_address(&thread.id, entry.ok_or("not stored")?)?
    };
    phone.runtime.update(|win: &mut Win, tx| {
        yd_panes::chat::pane::carry(win, tx, MESSAGE_FORK, &Target::Thing(to.clone()));
    });
    phone.until("the fork shows", |win, model| {
        let of = |thread: &yd_core::reduce::threads::Thread| {
            let asked = thread.transcript.messages.iter();
            thread.forked_from.is_some()
                && win.hub.try_borrow().is_ok_and(|hub| {
                    yd_ui::shown::thread(&hub, win.window).is_some_and(|now| now.id == thread.id)
                })
                && asked.filter(|message| message.opens_turn()).count() == 1
        };
        model.wire.threads.values().any(of)
    })?;
    phone.settled();
    assert_eq!(phone.reads(".composer.input")?, TYPED);
    Ok(())
}

#[test]
#[ignore = "journey: needs a built yi; run `just phone-journey` in desktop/"]
fn words_typed_while_a_real_turn_waits_join_it_unless_they_are_taken_back() -> Check {
    const BACK: &str = "lieber nicht 🙂";
    let host = Host::start()?;
    let mut phone = Phone::first_run(&host.home.with_file_name("phone"));
    phone.pair(&host.relay, &host.code()?)?;
    phone.joined()?;
    phone.prompted_once(&host.project())?;
    host.hold_turns(1)?;
    let mut other = Phone::first_run(&host.home.with_file_name("second"));
    other.pair(&host.relay, &host.code()?)?;
    other.joined()?;
    other.session_opened()?;
    phone.sent()?;
    phone.waits()?;
    phone.says(TYPED)?;
    phone.says(BACK)?;
    phone.press(".composer.queued.1.edit")?;
    phone.until("the words are back in the box", |_, model| {
        let mut waiting = model
            .wire
            .threads
            .keys()
            .flat_map(|id| model.wire.queued(id));
        waiting.next() == Some(TYPED) && waiting.next().is_none()
    })?;
    phone.settled();
    assert_eq!(phone.reads(".composer.input")?, BACK);
    phone.allowed()?;
    // The turn that was running read the first, and nothing sent the one taken back.
    phone.holds(&[PROMPT, PROMPT, TYPED])?;
    other.holds(&[PROMPT, PROMPT, TYPED])?;
    let held = said(&phone.runtime.state.hub.try_borrow()?.model);
    let last = held.iter().rposition(|(_, words)| words == PROMPT);
    let joined = held.iter().skip(last.ok_or("no prompt")?);
    let before = joined.take_while(|(_, words)| words != TYPED);
    assert!(
        before.clone().all(|(_, words)| !words.contains("done")),
        "{held:?}"
    );
    assert_eq!(host.user_messages()?, 3);
    Ok(())
}

/// Dies with Return pressed as a turn ends: the host takes the words and holds them unread.
#[test]
#[ignore = "journey: needs a built yi; run `just phone-journey` in desktop/"]
fn words_that_reach_a_real_host_just_after_the_turn_are_answered_once() -> Check {
    let host = Host::start()?;
    let mut phone = Phone::first_run(&host.home.with_file_name("phone"));
    phone.pair(&host.relay, &host.code()?)?;
    phone.joined()?;
    phone.prompted_once(&host.project())?;
    // The turn is over on the host as the app, which has not heard, gives it the words.
    let id = {
        let hub = phone.runtime.state.hub.try_borrow()?;
        let id = hub.model.wire.threads.keys().next();
        id.ok_or("no session")?.clone()
    };
    let to = Address::new(Kind::Thread, id.as_str())?;
    let run = Ran {
        text: Some(TYPED.to_owned()),
        ..Ran::new(STEER).on(Target::Thing(to))
    };
    dispatch(&mut phone.runtime.state, Msg::Command(Route::Wire, run));
    phone.holds(&[PROMPT, TYPED])?;
    let last = said(&phone.runtime.state.hub.try_borrow()?.model).pop();
    assert!(last.is_some_and(|(user, _)| !user), "it was answered");
    assert_eq!(host.user_messages()?, 2);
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
    phone.begins()?;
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
    next.rests();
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

/// The folders of the project's copies that a session holds.
fn copies(home: &Path) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let mut held = Vec::new();
    for pool in std::fs::read_dir(home.join(".yi/lanes"))?.flatten() {
        for file in std::fs::read_dir(pool.path())?.flatten() {
            let path = file.path();
            let state = std::fs::read_to_string(&path).unwrap_or_default();
            let state: serde_json::Value = serde_json::from_str(&state).unwrap_or_default();
            if state["session"].is_string() {
                held.push(path.with_extension(""));
            }
        }
    }
    Ok(held)
}

/// Incident: a chat dropped as idle while a person read came back in another copy of the project,
/// so the press that begins typing was lost and what was typed next went nowhere.
#[test]
#[ignore = "journey: needs a built yi; run `just phone-journey` in desktop/"]
fn a_chat_dropped_while_a_person_reads_takes_the_next_press_and_every_letter() -> Check {
    let host = Host::dropping("{}", Some("4000"))?;
    let root = PathBuf::from(host.project());
    std::fs::write(root.join(FILE), "// 日本\nlet limit = 20;\n")?;
    git(&root, &["init", "-q"])?;
    git(&root, &["add", FILE])?;
    git(&root, &["commit", "-q", "-m", "é"])?;
    let mut phone = Phone::first_run(&host.home.with_file_name("phone"));
    phone.pair(&host.relay, &host.code()?)?;
    phone.joined()?;
    phone.prompted_once(&host.project())?;
    // The second has the second copy, so it is not the lowest free one once both are dropped.
    let mut threads = phone
        .runtime
        .state
        .hub
        .try_borrow()?
        .model
        .wire
        .threads
        .clone();
    let first = threads.pop_first().ok_or("no chat")?.0;
    let place = thread_list::thing(Kind::Place, &host.project()).ok_or("no place")?;
    let new = Msg::Command(Route::Wire, Ran::new(NEW).on(place));
    dispatch(&mut phone.runtime.state, new);
    let second = move |model: &Model| {
        let mut threads = model.wire.threads.values();
        threads.find(|thread| thread.id != first).cloned()
    };
    phone.until("the second is listed", |_, model| second(model).is_some())?;
    let own = second(&phone.runtime.state.hub.try_borrow()?.model).ok_or("no second")?;
    let row = format!("{}.sidebar-row", own.id.as_str());
    phone.back_to(&row)?;
    phone.press(&row)?;
    phone.sent()?;
    phone.until("the second has answered", |_, model| {
        second(model).is_some_and(|thread| matches!(thread.state, Run::Idle { stop: Some(_) }))
    })?;
    let lane = second(&phone.runtime.state.hub.try_borrow()?.model).and_then(|own| own.workdir);
    let lane = lane.ok_or("it has no copy")?.cwd;
    assert!(
        lane.ends_with("/1") && copies(&host.home)?.len() == 2,
        "{lane}"
    );
    let read = DraftId {
        thread: own.id,
        path: format!("{lane}/{FILE}"),
    };
    let file = format!("yi://file/{FILE}").parse()?;
    phone
        .runtime
        .update(move |win, tx| open_file(win, tx, file));
    let typed = |model: &Model| model.wire.drafts.get(&read).cloned();
    phone.until("the file may be typed into", |_, model| {
        typed(model).is_some_and(|draft| draft.writable())
    })?;
    phone.until("both chats are dropped", |_, _| {
        copies(&host.home).is_ok_and(|held| held.is_empty())
    })?;
    phone.begins()?;
    for letter in ["m", "i", "ñ", "e", " "] {
        phone.runtime.key(KeyEvent::from(Key::Text(letter.into())));
        phone.frame();
    }
    phone.until("the host keeps the words", |_, model| {
        typed(model).is_some_and(|draft| draft.safe() && draft.text.contains("miñe "))
    })
}

/// Dies with a phone that runs the host's tests before a press, cannot show why one failed, put it
/// on a message, stop a run with every process it began, or hand a test to the debugger.
#[test]
#[ignore = "journey: needs a built yi; run `just phone-journey` in desktop/"]
fn the_hosts_tests_run_from_the_phone_and_stop_when_it_says() -> Check {
    let host = Host::start()?;
    let root = PathBuf::from(host.project());
    tested(&root)?;
    let mut phone = Phone::first_run(&host.home.with_file_name("phone"));
    phone.pair(&host.relay, &host.code()?)?;
    phone.joined()?;
    phone.prompted_once(&host.project())?;
    phone.press("narrow.bar.all")?;
    phone.press("narrow.all.tests")?;
    phone.until("the tests are listed", |_, model| {
        bench(model).is_some_and(|bench| bench.synced() && bench.total() == 2)
    })?;
    assert!(!root.join("ran").exists(), "a runner ran with no press");
    phone.press(".run-all")?;
    phone.until("the run is over", |_, model| {
        ran(model).is_some_and(|(state, failed)| *state == RunState::Done && failed == 1)
    })?;
    phone.press(".test.src/calc.test.ts.日本 > is off by one")?;
    phone.until("the reason shows", |_, model| {
        bench(model).is_some_and(|bench| bench.picked().is_some())
    })?;
    phone.press(".add")?;
    phone.until("it waits on the message", |_, model| {
        let said = model.attached.things.first();
        said.and_then(|thing| thing.excerpt.as_deref())
            .is_some_and(|said| said.contains("expected 3 to be 4"))
    })?;
    let beats = root.join("beats");
    std::fs::write(root.join("hold"), "")?;
    phone.press(".again")?;
    phone.until("the run holds", |_, _| beats.exists())?;
    phone.press(".stop")?;
    phone.until("the run is stopped", |_, model| {
        ran(model).is_some_and(|(state, _)| *state == RunState::Stopped)
    })?;
    let count = std::fs::metadata(&beats)?.len();
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(std::fs::metadata(&beats)?.len(), count, "it runs on");
    phone.press(".debug")?;
    phone.until("the debugger names what is missing", |_, model| {
        debugged(model).is_some_and(|state| state.status == DebugStatus::Missing)
    })?;
    phone.until("its pane is in front", |win, model| {
        let front = model.grid.fills(win.window);
        front.and_then(|pane| model.grid.kind(pane)) == Some(PaneKind::Debugger)
    })?;
    Ok(())
}

/// Two tests of the project, and a vitest of its own that writes the report the real one wrote for
/// them. With a file `hold` there it and a process it starts go on until they are stopped.
fn tested(root: &Path) -> Check {
    let bin = root.join("node_modules/.bin/vitest");
    std::fs::create_dir_all(root.join("src"))?;
    std::fs::create_dir_all(bin.with_file_name(""))?;
    std::fs::write(
        root.join("package.json"),
        r#"{"devDependencies": {"vitest": "*"}}"#,
    )?;
    std::fs::write(
        root.join(TESTED),
        "test('adds', () => {})\ndescribe('日本', () => {\n  it('is off by one', () => {})\n})\n",
    )?;
    let name = root.canonicalize()?.join(TESTED);
    let report = serde_json::json!({"testResults": [{"name": name, "status": "failed", "message": "",
        "assertionResults": [
            {"ancestorTitles": [], "title": "adds", "status": "passed", "duration": 1.5,
             "failureMessages": []},
            {"ancestorTitles": ["日本"], "title": "is off by one", "status": "failed", "duration": 4.0,
             "failureMessages": ["AssertionError: expected 3 to be 4 // Object.is equality"]}]}]});
    std::fs::write(root.join("report.json"), report.to_string())?;
    let script = "#!/bin/sh\ntouch ran\nif [ -f hold ]; then\n  \
        (for n in $(seq 60); do echo . >> beats; sleep 0.1; done) &\n  wait\nfi\n\
        for arg in \"$@\"; do case \"$arg\" in --outputFile*) cat report.json > \"${arg#*=}\";; esac; done\n\
        exit 1\n";
    std::fs::write(&bin, script)?;
    std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    Ok(())
}

const TESTED: &str = "src/calc.test.ts";

fn bench(model: &Model) -> Option<&Bench> {
    let thread = model.wire.threads.values().next()?;
    model.wire.benches.get(&thread.id)
}

fn ran(model: &Model) -> Option<(&RunState, usize)> {
    let bench = bench(model)?;
    Some((&bench.run()?.state, bench.counts().failed))
}

/// Dies with a phone that cannot set a breakpoint, start a program or step it, or whose own death
/// ends the program or hides it from the next one.
#[test]
#[ignore = "journey: needs a built yi; run `just phone-journey` in desktop/"]
fn a_program_paused_from_a_phone_that_dies_is_stepped_and_stopped_from_the_next() -> Check {
    let host = Host::start()?;
    let root = PathBuf::from(host.project());
    // The debugger is the recording of a real `debugpy`, as the project's own Python starts it.
    let dap = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../crates/runtime/tests/fixtures");
    let dap = dap.join("dap").canonicalize()?;
    std::fs::copy(dap.join("take.py"), root.join("take.py"))?;
    std::fs::create_dir_all(root.join(".venv/bin"))?;
    let python = root.join(".venv/bin/python");
    // Less the two asks for a long value, which this phone never opens.
    let tape = std::fs::read_to_string(dap.join("debugpy-take.jsonl"))?;
    let kept = tape.lines().filter(|line| {
        let step: serde_json::Value = serde_json::from_str(line).unwrap_or_default();
        let (sent, msg) = (step["dir"] == "send", &step["msg"]);
        let asked = if sent {
            &msg["seq"]
        } else {
            &msg["request_seq"]
        };
        !(asked == 11 || asked == 12)
    });
    let kept: Vec<&str> = kept.collect();
    let tape = root.with_file_name("take.jsonl");
    std::fs::write(&tape, kept.join("\n"))?;
    let adapter = dap.join("adapter.py");
    let script = format!(
        "#!/bin/sh\n[ \"$1\" = -m ] || exit 0\nexec python3 '{}' replay '{}'\n",
        adapter.display(),
        tape.display()
    );
    std::fs::write(&python, script)?;
    std::fs::set_permissions(&python, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;

    let mut phone = Phone::first_run(&host.home.with_file_name("phone"));
    phone.pair(&host.relay, &host.code()?)?;
    phone.joined()?;
    phone.prompted_once(&host.project())?;
    let file = "yi://file/take.py".parse()?;
    let open = move |win: &mut Win, tx: &mut Tx| open_file(win, tx, file);
    phone.runtime.update(open);
    phone.until("the file may be typed into", |_, model| {
        let mut drafts = model.wire.threads.values().filter_map(|thread| {
            let path = format!("{}/take.py", thread.cwd);
            let thread = thread.id.clone();
            model.wire.drafts.get(&DraftId { thread, path })
        });
        drafts.any(Draft::writable)
    })?;
    phone.held(".L6")?;
    phone.press(".row.lines.break")?;
    phone.until("the breakpoint is kept", |_, model| {
        debugged(model).is_some_and(|state| state.breakpoints.len() == 1)
    })?;
    phone.debugger()?;
    phone.typed(".watch.input", "now")?;
    phone.runtime.key(KeyEvent::from(Key::Enter));
    phone.until("the watch is kept", |_, model| {
        debugged(model).is_some_and(|state| state.watches.len() == 1)
    })?;
    // The line begins with the file that is open.
    phone.typed(".start.input", " --é")?;
    // Typed and left, and the phone is turned and back, before Start is pressed.
    phone.reached(".breakpoints.heading")?;
    for size in [(SIZE.1, SIZE.0), SIZE] {
        phone.runtime.set_viewport(size, 3.0);
        for _ in 0..30 {
            phone.frame();
        }
    }
    phone.reached(".source.state.start")?;
    phone.until("the program stops there", |_, model| paused(model, 6))?;
    drop(phone);

    let mut next = Phone::first_run(&host.home.with_file_name("next"));
    next.pair(&host.relay, &host.code()?)?;
    next.joined()?;
    next.until("the session is listed", |_, model| {
        !model.wire.threads.is_empty()
    })?;
    next.listed()?;
    next.debugger()?;
    next.until("the program still stands", |_, model| paused(model, 6))?;
    next.reached(".variables.row.var:bucket")?;
    next.until("what the value holds is shown", |_, model| {
        debugged(model).is_some_and(|state| state.variables.iter().any(|v| v.id == "bucket.'é'"))
    })?;
    next.press(".control.step-over")?;
    next.until("the program steps", |_, model| paused(model, 7))?;
    next.press(".control.stop")?;
    next.until("the program is stopped", |_, model| {
        let stopped = |state: &DebugState| state.status == DebugStatus::Stopped;
        debugged(model).is_some_and(stopped)
    })
}

/// Dies with a clash a phone cannot settle, the change nobody clashed over lost, or the settled
/// text not what the host writes.
#[test]
#[ignore = "journey: needs a built yi; run `just phone-journey` in desktop/"]
fn a_clash_is_settled_on_a_phone_and_saved_by_the_host() -> Check {
    let host = Host::start()?;
    let file = PathBuf::from(host.project()).join(FILE);
    let was = "// 日本\n\n\n\nlet limit = 20;\n";
    std::fs::write(&file, was)?;
    let mut phone = Phone::first_run(&host.home.with_file_name("phone"));
    phone.pair(&host.relay, &host.code()?)?;
    phone.joined()?;
    phone.prompted_once(&host.project())?;
    phone.opened()?;
    phone.begins()?;
    phone.runtime.key(KeyEvent::from(Key::Text("mine ".into())));
    phone.until("the host keeps the words", |_, model| {
        draft(model).is_some_and(|draft| draft.dirty() && draft.safe())
    })?;
    std::fs::write(&file, was.replace("//", "/// of").replace("20", "25"))?;
    phone.until("the changed file is told", |_, model| {
        draft(model).is_some_and(|draft| draft.clash().is_some())
    })?;
    phone.rests();
    phone.press(".compare")?;
    let left = |model: &Model| {
        let settling = draft(model)?.settling()?;
        Some(settling.screen.as_ref()?.left())
    };
    phone.until("the clash is shown", |_, model| left(model) == Some(1))?;
    phone.rests();
    phone.press(".settle.both")?;
    phone.until("the clash is settled", |_, model| left(model) == Some(0))?;
    phone.rests();
    phone.press(".save")?;
    phone.until("the save is told", |_, model| {
        draft(model).is_some_and(|draft| !draft.dirty())
    })?;
    assert_eq!(
        std::fs::read_to_string(&file)?,
        "mine // 日本\n/// of 日本\n\n\n\nlet limit = 25;\n"
    );
    Ok(())
}

/// Dies with a phone's save missing from the file's timeline, a version that writes the file
/// before Save does, or a file deleted on the computer that the phone cannot bring back.
#[test]
#[ignore = "journey: needs a built yi; run `just phone-journey` in desktop/"]
fn a_phone_puts_an_older_version_back_and_brings_a_deleted_file_back() -> Check {
    let host = Host::start()?;
    let file = PathBuf::from(host.project()).join(FILE);
    let first = "// 日本\nlet limit = 20;\n";
    std::fs::write(&file, first)?;
    let mut phone = Phone::first_run(&host.home.with_file_name("phone"));
    phone.pair(&host.relay, &host.code()?)?;
    phone.joined()?;
    phone.prompted_once(&host.project())?;
    phone.opened()?;
    phone.begins()?;
    phone.runtime.key(KeyEvent::from(Key::Text("mine ".into())));
    phone.until("the host keeps the words", |_, model| {
        draft(model).is_some_and(|draft| draft.dirty() && draft.safe())
    })?;
    let saved = |phone: &mut Phone| -> Check {
        phone.press(".save")?;
        phone.until("the save is told", |_, model| {
            draft(model).is_some_and(|draft| !draft.dirty())
        })
    };
    saved(&mut phone)?;
    let mine = std::fs::read_to_string(&file)?;
    assert!(mine.contains("mine "));

    phone.change("Saved in an editor")?;
    phone.press(".past.before")?;
    phone.until("the first text is back, unsaved", |_, model| {
        draft(model).is_some_and(|draft| draft.dirty() && draft.safe() && draft.text == first)
    })?;
    assert_eq!(std::fs::read_to_string(&file)?, mine, "not written yet");
    saved(&mut phone)?;
    assert_eq!(std::fs::read_to_string(&file)?, first);

    std::fs::remove_file(&file)?;
    phone.until("the deleted file is told", |_, model| {
        draft(model).is_some_and(|draft| draft.read_only().is_some())
    })?;
    phone.change("Saved in an editor")?;
    phone.press(".past.restore")?;
    phone.until("its text is back, unsaved", |_, model| {
        draft(model).is_some_and(|draft| draft.dirty() && draft.safe() && draft.text == first)
    })?;
    assert!(!file.exists(), "not written yet");
    saved(&mut phone)?;
    assert_eq!(std::fs::read_to_string(&file)?, first);
    Ok(())
}

/// Dies with a phone's save gone from the file's timeline once commits made on the computer renamed
/// the file, or with those commits not saying what it was named before.
#[test]
#[ignore = "journey: needs a built yi; run `just phone-journey` in desktop/"]
fn a_file_renamed_on_the_computer_keeps_its_past_on_the_phone() -> Check {
    let host = Host::start()?;
    let project = PathBuf::from(host.project());
    std::fs::write(
        project.join(FILE),
        "// 日本\nlet limit = 20;\nuse(limit);\n",
    )?;
    let commit = |words: &str| -> Check {
        // Git's clock has whole seconds, and one second's changes have no order in it.
        let second = || UNIX_EPOCH.elapsed().map(|now| now.as_secs());
        let before = second()?;
        while second()? == before {
            std::thread::sleep(Duration::from_millis(20));
        }
        let who = ["-c", "user.name=Ada", "-c", "user.email=ada@example.com"];
        for args in [
            &["init", "-q"][..],
            &["add", "-A"],
            &["commit", "-qm", words],
        ] {
            let mut git = started(Path::new("git"), &host.home);
            let done = git.args(who).args(args).current_dir(&project).output()?;
            if !done.status.success() {
                return Err(String::from_utf8_lossy(&done.stderr).into_owned().into());
            }
        }
        Ok(())
    };
    let mut phone = Phone::first_run(&host.home.with_file_name("phone"));
    phone.pair(&host.relay, &host.code()?)?;
    phone.joined()?;
    phone.prompted_once(&host.project())?;
    // After the session: one made in a repository works in a copy of its own.
    commit("Start")?;
    phone.opened()?;
    phone.begins()?;
    phone.runtime.key(KeyEvent::from(Key::Text("mine ".into())));
    phone.until("the host keeps the words", |_, model| {
        draft(model).is_some_and(|draft| draft.dirty() && draft.safe())
    })?;
    phone.press(".save")?;
    phone.until("the save is told", |_, model| {
        draft(model).is_some_and(|draft| !draft.dirty())
    })?;
    let other = "旧 cap.rs";
    std::fs::rename(project.join(FILE), project.join(other))?;
    commit("Name it")?;
    std::fs::rename(project.join(other), project.join(FILE))?;
    commit("Name it back")?;

    phone.change("Name it back")?;
    let hub = phone.runtime.state.hub.try_borrow()?;
    let rows = past(&hub.model).ok_or("no timeline")?.rows();
    let told: Vec<_> = rows.iter().map(|row| (&*row.title, row.under())).collect();
    let back = format!("Ada · renamed from {other}");
    let away = format!("Ada · renamed from {FILE} · then {other}");
    let wants = [
        ("Name it back", &*back),
        ("Name it", &away),
        ("Saved in an editor", "You · in run the command"),
        ("Start", "Ada"),
    ];
    let told: Vec<_> = told
        .iter()
        .map(|(title, under)| (*title, &**under))
        .collect();
    assert_eq!(told, wants);
    drop(hub);
    let shown = phone.runtime.elements();
    let mut said = shown.iter().filter_map(|e| e.text.as_deref());
    assert!(said.any(|said| said.ends_with(&back)), "on its screen");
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
    phone.begins()?;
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
    phone.rests();
    phone.press(".found.0")?;
    let symbol = "é.último\n// ".len();
    phone.until("the symbol is gone to", |win, _| caret(win) == Some(symbol))?;
    phone.help_key("rename")?;
    phone.rests();
    phone.typed(".help.field", "né")?;
    phone.runtime.key(KeyEvent::from(Key::Enter));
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
    phone.press(".more")?;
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
        finder(model).is_some_and(|finder| !finder.changing() && !finder.can_undo())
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

/// What the shown session has uncommitted, once its host has said.
fn uncommitted(model: &Model) -> Option<&Uncommitted> {
    let id = model.wire.threads.keys().next()?;
    model.wire.commits.get(id)
}

/// Dies with an unticked piece in the commit, the repository's hook not run, a refusal the phone
/// does not show, or the sheet left up over a finished commit.
#[test]
#[ignore = "journey: needs a built yi; run `just phone-journey` in desktop/"]
fn a_phone_commits_one_piece_of_two_past_a_hook_that_first_refuses() -> Check {
    let host = Host::start()?;
    let project = PathBuf::from(host.project());
    let lines = |from: &str, to: &str| -> String {
        let line = |n: u32| match n {
            2 => format!("{from}\n"),
            28 => format!("{to}\n"),
            _ => format!("line {n}\n"),
        };
        (1..=30).map(line).collect()
    };
    std::fs::write(project.join(FILE), lines("line 2", "line 28"))?;
    let hooks = project.join(".git/hooks");
    let hooked = hooks.display().to_string();
    git(&project, &["init", "-q", "-b", "main"])?;
    git(&project, &["config", "core.hooksPath", &hooked])?;
    git(&project, &["config", "commit.gpgsign", "false"])?;
    git(&project, &["config", "user.name", "t"])?;
    git(&project, &["config", "user.email", "t@example.invalid"])?;
    git(&project, &["add", "."])?;
    git(&project, &["commit", "-qm", "Seed"])?;
    std::fs::create_dir_all(&hooks)?;
    let once =
        "#!/bin/sh\n[ -e \"$0.ran\" ] && exit 0\ntouch \"$0.ran\"\necho 'not yet 日本'\nexit 1\n";
    let hook = hooks.join("pre-commit");
    std::fs::write(&hook, once)?;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))?;

    let mut phone = Phone::first_run(&host.home.with_file_name("phone"));
    phone.pair(&host.relay, &host.code()?)?;
    phone.joined()?;
    phone.prompted_once(&host.project())?;
    phone.press("narrow.bar.changes")?;
    phone.until("the host says what is uncommitted", |_, model| {
        uncommitted(model).is_some_and(|commit| commit.shown.is_some())
    })?;
    let branch = uncommitted(&phone.runtime.state.hub.try_borrow()?.model)
        .and_then(|commit| commit.shown.as_ref()?.branch.clone())
        .ok_or("no branch")?;
    let trees = git(&project, &["worktree", "list", "--porcelain"])?;
    let on = format!("branch refs/heads/{branch}");
    let tree = trees
        .split("\n\n")
        .find(|tree| tree.lines().any(|line| line == on))
        .and_then(|tree| tree.lines().find_map(|line| line.strip_prefix("worktree ")))
        .ok_or("no folder is on the branch")?;
    let tree = PathBuf::from(tree);
    std::fs::write(tree.join(FILE), lines("wanted 日本", "unwanted"))?;
    phone.until("both pieces are there", |_, model| {
        uncommitted(model).is_some_and(|commit| commit.tally().pieces == 2)
    })?;
    phone.press(&format!(".tick.{FILE}:1"))?;
    phone.until("one piece is ticked", |_, model| {
        uncommitted(model).is_some_and(|commit| commit.tally().picked == 1)
    })?;
    phone.press(".foot.open")?;
    phone.typed(".foot.message", "Keep the wanted line")?;
    phone.until("the message is kept", |_, model| {
        uncommitted(model).is_some_and(|commit| commit.message == "Keep the wanted line")
    })?;
    phone.press(".foot.commit")?;
    phone.until("the hook's refusal arrives", |_, model| {
        uncommitted(model).is_some_and(|commit| commit.said.as_ref().is_some_and(|(well, _)| !well))
    })?;
    phone.rect(".foot.output")?;
    let printed = uncommitted(&phone.runtime.state.hub.try_borrow()?.model)
        .map(|commit| commit.output.clone());
    assert!(
        printed
            .as_ref()
            .is_some_and(|said| said.contains("not yet 日本")),
        "{printed:?}"
    );
    assert_eq!(git(&tree, &["log", "-1", "--format=%s"])?, "Seed\n");

    // The sheet grew by what the hook printed: its button is pressed where it comes to rest.
    for _ in 0..60 {
        phone.frame();
    }
    phone.press(".foot.commit")?;
    phone.until("the commit is made", |_, model| {
        uncommitted(model).is_some_and(|commit| commit.said.as_ref().is_some_and(|(well, _)| *well))
    })?;
    let subject = git(&tree, &["log", "-1", "--format=%s"])?;
    assert_eq!(subject, "Keep the wanted line\n");
    let took = git(&tree, &["show", &format!("HEAD:{FILE}")])?;
    assert_eq!(took, lines("wanted 日本", "line 28"));
    let left = std::fs::read_to_string(tree.join(FILE))?;
    assert_eq!(left, lines("wanted 日本", "unwanted"));
    for _ in 0..60 {
        phone.frame();
    }
    assert!(phone.rect(".foot.sheet").is_err(), "the sheet stays up");
    phone.until("only the left piece is uncommitted", |_, model| {
        uncommitted(model).is_some_and(|commit| {
            let tally = commit.tally();
            (tally.pieces, tally.picked) == (1, 0)
        })
    })?;
    phone.until("the branch lists the commit", |_, model| {
        model.tables.get(CHANGES).is_some_and(|table| {
            let mut rows = (0..table.len()).filter_map(|n| table.get(n));
            rows.any(|row| row.words("subject") == Some("Keep the wanted line"))
        })
    })
}

/// Dies with a tile of All that opens on a spinner nothing ever ends: each panel a phone is
/// offered, over a real host with no Mac app, comes to rest on what it holds or says it lacks.
#[test]
#[ignore = "journey: needs a built yi; run `just phone-journey` in desktop/"]
fn every_tile_of_all_comes_to_rest_over_a_host_with_no_mac_app() -> Check {
    let host = Host::start()?;
    let dir = host.home.with_file_name("phone");
    let mut phone = Phone::first_run(&dir);
    if let Ok(mut hub) = phone.runtime.state.hub.try_borrow_mut() {
        // As the app's start does, from a folder no plugin was ever put in.
        yd_panes::script_pane::pane::open(&mut hub, dir.join("panes"));
    }
    phone.pair(&host.relay, &host.code()?)?;
    phone.joined()?;
    phone.prompted_once(&host.project())?;
    phone.press("narrow.bar.all")?;
    phone.settled();
    let tiles: Vec<(String, String)> = {
        let shown = phone.runtime.elements();
        let tiles = shown.iter().filter(|e| !e.exiting && e.role == "button");
        let tiles = tiles.filter_map(|e| Some((e.key.clone()?, e.label.clone()?)));
        let tiles = tiles.filter(|(key, _)| key.starts_with("narrow.all."));
        tiles.filter(|(key, _)| key != "narrow.all.new").collect()
    };
    assert!(tiles.len() > 15, "{tiles:?}");
    let mut spins = Vec::new();
    for (key, label) in &tiles {
        let slug = key.trim_start_matches("narrow.all.");
        let kind = yd_core::pane::PaneKind::from_slug(slug).ok_or("no kind")?;
        phone
            .runtime
            .update(move |win: &mut Win, tx: &mut rune::Tx| {
                yd_panes::compact::show(win, tx, kind);
            });
        phone.settled();
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(12) && phone.rect(".state.late").is_ok() {
            phone.settled();
            std::thread::sleep(Duration::from_millis(50));
        }
        if phone.rect(".state.late").is_ok() {
            spins.push(label);
        }
    }
    assert!(spins.is_empty(), "{spins:?}");
    Ok(())
}
