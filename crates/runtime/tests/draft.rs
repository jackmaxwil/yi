//! A person's unsaved edits, end to end: the apps' own [`Buffer`] typing against the host's
//! keeper over a real folder, two apps at once where two are the point.
use std::error::Error;
use std::path::{Path, PathBuf};

use yi_runtime::draft::{answer, changed, drafts_dir};
use yi_types::draft::{Buffer, DraftAsk, DraftResult, MAX_DRAFT, hash};

use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

const FILE: &str = "src/rate_limit.rs";
const TEXT: &str = "fn limit() {\n    let naïve = 1; // 日本\n}\n";

struct Desk {
    home: PathBuf,
    root: PathBuf,
    _dir: Scratch,
}

impl Desk {
    fn new(text: &[u8]) -> Result<Self, Box<dyn Error>> {
        let dir = Scratch::new("yi-draft")?;
        let (home, root) = (dir.join("home"), dir.join("repo"));
        std::fs::create_dir_all(root.join("src"))?;
        std::fs::create_dir_all(&home)?;
        std::fs::write(root.join(FILE), text)?;
        Ok(Self {
            home,
            root,
            _dir: dir,
        })
    }

    fn ask(&self, ask: DraftAsk) -> Result<DraftResult, String> {
        answer(&self.home, &self.root, FILE, ask)
    }

    fn file(&self) -> std::io::Result<String> {
        std::fs::read_to_string(self.root.join(FILE))
    }

    fn put(&self, text: &str) -> std::io::Result<()> {
        std::fs::write(self.root.join(FILE), text)
    }
}

/// One app with the file open: the text on its screen and its side of the draft.
#[derive(Default)]
struct App {
    now: String,
    buffer: Buffer,
    refused: Option<String>,
    saved: bool,
}

impl App {
    fn open(desk: &Desk) -> Self {
        let mut app = Self {
            buffer: Buffer::new(),
            ..Self::default()
        };
        app.settle(desk);
        app
    }

    /// Sends asks until none is left, as the app's timer does.
    fn settle(&mut self, desk: &Desk) {
        for _ in 0..8 {
            let Some(ask) = self.buffer.next(&self.now) else {
                return;
            };
            let answered = self.buffer.answered(desk.ask(ask), &self.now);
            if let Some(text) = answered.replace {
                self.now = text;
            }
            self.saved |= answered.saved;
            self.refused = answered.refused;
        }
    }

    fn type_over(&mut self, from: &str, to: &str) {
        self.now = self.now.replacen(from, to, 1);
    }
}

#[test]
fn an_app_that_dies_mid_typing_leaves_its_text_for_the_next_one() -> TestResult {
    let desk = Desk::new(TEXT.as_bytes())?;
    let mut mac = App::open(&desk);
    assert_eq!(mac.now, TEXT);
    mac.type_over("1; // 日本", "2; // 日本語");
    mac.settle(&desk);
    let typed = mac.now.clone();
    drop(mac);
    assert_eq!(desk.file()?, TEXT, "a draft never writes the file");
    let mut phone = App::open(&desk);
    assert_eq!(phone.now, typed);
    assert!(phone.buffer.dirty(&phone.now));
    phone.buffer.save();
    phone.settle(&desk);
    assert!(phone.saved);
    assert_eq!(desk.file()?, typed);
    assert!(!phone.buffer.dirty(&phone.now));
    let left = std::fs::read_dir(drafts_dir(&desk.home))?.count();
    assert_eq!(left, 0, "a save leaves no draft behind");
    Ok(())
}

/// The file moves after the first key was sent, and before it: neither save may land.
#[test]
fn a_save_never_overwrites_a_file_that_changed_under_the_draft() -> TestResult {
    for typed_first in [true, false] {
        let desk = Desk::new(TEXT.as_bytes())?;
        let mut app = App::open(&desk);
        app.type_over("limit", "mine");
        if typed_first {
            app.settle(&desk);
        }
        let theirs = TEXT.replace("limit", "yis");
        desk.put(&theirs)?;
        app.buffer.save();
        app.settle(&desk);
        let case = format!("typed_first={typed_first}");
        assert!(!app.saved, "{case}");
        assert_eq!(desk.file()?, theirs, "{case}");
        assert!(app.now.contains("fn mine()"), "{case}: {}", app.now);
        let clash = app.buffer.clash().ok_or(case.clone())?;
        assert_eq!(clash.text.as_deref(), Some(theirs.as_str()), "{case}");
        // Keeping the person's text is over the file they were shown, and a second move asks again.
        let again = TEXT.replace("limit", "yis_again");
        desk.put(&again)?;
        app.buffer.keep_mine();
        app.buffer.save();
        app.settle(&desk);
        assert_eq!(desk.file()?, again, "{case}");
        app.buffer.keep_mine();
        app.buffer.save();
        app.settle(&desk);
        assert_eq!(desk.file()?, app.now, "{case}");
        assert!(app.buffer.clash().is_none(), "{case}");
    }
    Ok(())
}

#[test]
fn taking_the_files_text_drops_the_draft() -> TestResult {
    let desk = Desk::new(TEXT.as_bytes())?;
    let mut app = App::open(&desk);
    app.type_over("limit", "mine");
    app.settle(&desk);
    desk.put("theirs\n")?;
    app.buffer.look();
    app.settle(&desk);
    assert!(app.buffer.clash().is_some());
    app.buffer.take_theirs(&app.now);
    app.settle(&desk);
    assert_eq!(app.now, "theirs\n");
    assert!(!app.buffer.dirty(&app.now) && app.buffer.clash().is_none());
    Ok(())
}

#[test]
fn two_apps_typing_in_one_file_lose_neither_ones_words() -> TestResult {
    let desk = Desk::new(TEXT.as_bytes())?;
    let (mut mac, mut phone) = (App::open(&desk), App::open(&desk));
    mac.type_over("limit", "from_the_mac");
    phone.type_over("}\n", "}\n// from the phone é\n");
    mac.settle(&desk);
    phone.settle(&desk);
    mac.buffer.look();
    mac.settle(&desk);
    assert_eq!(mac.now, phone.now);
    assert!(mac.now.contains("from_the_mac") && mac.now.contains("from the phone é"));
    // Both at one place at once: side by side, neither gone.
    mac.type_over("naïve", "naïveMAC");
    phone.type_over("naïve", "naïvePHONE");
    mac.settle(&desk);
    phone.settle(&desk);
    assert!(
        phone.now.contains("MAC") && phone.now.contains("PHONE"),
        "{}",
        phone.now
    );
    Ok(())
}

/// The app shows the file itself until it may be edited; that text is nobody's edit.
#[test]
fn a_file_that_could_not_be_edited_is_clean_once_it_can() -> TestResult {
    let desk = Desk::new(TEXT.as_bytes())?;
    let mut refused = App {
        now: TEXT.to_owned(),
        buffer: Buffer::new(),
        ..App::default()
    };
    refused.buffer.next(TEXT).ok_or("an open")?;
    let why = Err("unknown method _yi/draft".to_owned());
    refused.buffer.answered(why, TEXT);
    let mut open = App::open(&desk);
    std::fs::write(desk.root.join(FILE), [0xff, 0xfe, 0x00])?;
    let mut binary = App {
        now: "\u{fffd}".to_owned(),
        buffer: Buffer::new(),
        ..App::default()
    };
    for app in [&mut open, &mut binary] {
        let shown = app.now.clone();
        app.buffer.look();
        app.settle(&desk);
        assert!(app.buffer.read_only().is_some());
        assert_eq!(app.now, shown, "what is on screen stays");
        assert!(app.buffer.settled(&app.now), "nothing is owed");
    }
    desk.put("fn new() {}\n")?;
    for app in [&mut open, &mut binary, &mut refused] {
        app.buffer.look();
        app.settle(&desk);
        assert_eq!(app.now, "fn new() {}\n");
        assert!(!app.buffer.dirty(&app.now));
    }
    Ok(())
}

/// The answer to an edit is lost with the connection, and the edit is sent again.
#[test]
fn an_edit_sent_twice_is_made_once() -> TestResult {
    let desk = Desk::new(TEXT.as_bytes())?;
    let mut app = App::open(&desk);
    app.type_over("limit", "limit_limit");
    let ask = app.buffer.next(&app.now).ok_or("an edit")?;
    desk.ask(ask)?;
    app.buffer.lost();
    app.type_over("limit_limit", "limit_limit_more");
    app.settle(&desk);
    assert!(app.now.contains("fn limit_limit_more()"), "{}", app.now);
    assert_eq!(App::open(&desk).now, app.now);
    Ok(())
}

#[test]
fn line_endings_and_mode_are_what_they_were_after_a_save() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    for (name, before, shown) in [
        ("crlf", "a\r\nb\r\n", "a\nb\n"),
        ("mixed", "a\r\nb\n", "a\r\nb\n"),
        ("a doubled return", "a\r\r\nb\r\n", "a\r\r\nb\r\n"),
        ("no last newline", "a\nb", "a\nb"),
    ] {
        let desk = Desk::new(before.as_bytes())?;
        let at = desk.root.join(FILE);
        std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755))?;
        let mut app = App::open(&desk);
        assert_eq!(app.now, shown, "{name}");
        app.type_over("b", "bee");
        app.buffer.save();
        app.settle(&desk);
        assert_eq!(desk.file()?, before.replace('b', "bee"), "{name}");
        assert_eq!(at.metadata()?.permissions().mode() & 0o777, 0o755, "{name}");
    }
    Ok(())
}

/// Dies with a link in the folder replaced by a copy, its target left as it was.
#[test]
fn a_save_through_a_link_writes_the_file_it_names() -> TestResult {
    let desk = Desk::new(TEXT.as_bytes())?;
    let (link, real) = (desk.root.join(FILE), desk.root.join("real.rs"));
    std::fs::rename(&link, &real)?;
    std::os::unix::fs::symlink("../real.rs", &link)?;
    let mut app = App::open(&desk);
    app.type_over("limit", "mine");
    app.buffer.save();
    app.settle(&desk);
    assert!(app.saved && link.symlink_metadata()?.is_symlink());
    assert_eq!(std::fs::read_to_string(&real)?, app.now);
    Ok(())
}

/// Dies with unsaved words swept for their age: they have no other copy, and one whose file is
/// gone least of all. A draft goes once its file says the same and no one touched it for a month.
#[test]
fn a_draft_goes_only_when_its_file_says_the_same() -> TestResult {
    let day = std::time::Duration::from_secs(24 * 60 * 60);
    let same = |desk: &Desk, text: &str| std::fs::write(desk.root.join(FILE), text);
    let gone = |desk: &Desk, _: &str| std::fs::remove_file(desk.root.join(FILE));
    let other = |_: &Desk, _: &str| Ok(());
    type Then = fn(&Desk, &str) -> std::io::Result<()>;
    for (what, then, days, stays) in [
        ("in its file", same as Then, 31, false),
        ("in its file, newer", same, 29, true),
        ("unsaved", other, 400, true),
        ("its file gone", gone, 400, true),
    ] {
        let desk = Desk::new(TEXT.as_bytes())?;
        let mut app = App::open(&desk);
        app.type_over("limit", "mine");
        app.settle(&desk);
        then(&desk, &app.now)?;
        let kept = std::fs::read_dir(drafts_dir(&desk.home))?.next();
        let kept = kept.ok_or("no draft")??.path();
        #[expect(
            clippy::disallowed_methods,
            reason = "the sweep reads real ages, so the fixture sets real ones"
        )]
        let at = std::time::SystemTime::now() - day * days;
        std::fs::File::open(&kept)?.set_modified(at)?;
        let _swept = yi_runtime::retention::sweep(&desk.home, false);
        assert_eq!(kept.join("draft.json").is_file(), stays, "{what}");
    }
    Ok(())
}

#[test]
fn a_file_no_client_edits_says_why() -> TestResult {
    let at_cap = vec![b'a'; MAX_DRAFT];
    let desk = Desk::new(&at_cap)?;
    let mut app = App::open(&desk);
    assert_eq!(app.buffer.read_only(), None, "a file at the cap is edited");
    app.now.push('b');
    app.settle(&desk);
    let refused = app.refused.ok_or("one byte past the cap was kept")?;
    assert!(refused.contains("MAX_DRAFT"), "{refused}");
    std::fs::write(desk.root.join(FILE), vec![b'a'; MAX_DRAFT + 1])?;
    let past = desk.ask(DraftAsk::Open)?.read_only.ok_or("past the cap")?;
    assert!(past.contains("MAX_DRAFT"), "{past}");
    std::fs::write(desk.root.join(FILE), b"\xff\xfe\x00")?;
    let binary = desk.ask(DraftAsk::Open)?.read_only.ok_or("binary")?;
    assert!(binary.contains("not UTF-8"), "{binary}");
    Ok(())
}

#[test]
fn a_path_out_of_the_folder_is_refused() -> TestResult {
    let desk = Desk::new(TEXT.as_bytes())?;
    let secret = desk.home.join("secret.txt");
    std::fs::write(&secret, "key")?;
    std::os::unix::fs::symlink(&secret, desk.root.join("link.txt"))?;
    let secret = secret.to_string_lossy();
    for path in ["../home/secret.txt", "link.txt", &secret] {
        let refused = answer(&desk.home, &desk.root, path, DraftAsk::Open);
        let why = refused.err().ok_or(format!("{path} was opened"))?;
        assert!(
            why.contains("outside this session's folder"),
            "{path}: {why}"
        );
    }
    let inside = desk.root.join(FILE);
    let named = answer(
        &desk.home,
        &desk.root,
        &inside.to_string_lossy(),
        DraftAsk::Open,
    )?;
    assert_eq!(named.path, FILE, "an absolute path inside is the same file");
    Ok(())
}

#[test]
fn a_file_deleted_under_the_draft_is_made_again_only_when_asked() -> TestResult {
    for typed_first in [true, false] {
        let desk = Desk::new(TEXT.as_bytes())?;
        let mut app = App::open(&desk);
        app.type_over("limit", "mine");
        if typed_first {
            app.settle(&desk);
        }
        std::fs::remove_file(desk.root.join(FILE))?;
        app.buffer.save();
        app.settle(&desk);
        assert!(!desk.root.join(FILE).exists(), "typed_first={typed_first}");
        let clash = app.buffer.clash().ok_or("no clash")?;
        assert_eq!(clash.text, None);
        app.buffer.keep_mine();
        app.buffer.save();
        app.settle(&desk);
        assert_eq!(desk.file()?, app.now, "typed_first={typed_first}");
    }
    Ok(())
}

#[test]
fn a_damaged_draft_is_said_and_left_alone() -> TestResult {
    let desk = Desk::new(TEXT.as_bytes())?;
    let mut app = App::open(&desk);
    app.type_over("limit", "mine");
    app.settle(&desk);
    let kept = std::fs::read_dir(drafts_dir(&desk.home))?
        .next()
        .ok_or("no draft")??
        .path()
        .join("draft.json");
    std::fs::write(&kept, "{\"text\":")?;
    let why = desk.ask(DraftAsk::Open).err().ok_or("it was read")?;
    assert!(why.contains("is damaged"), "{why}");
    assert_eq!(std::fs::read_to_string(&kept)?, "{\"text\":");
    Ok(())
}

/// Sixteen threads begin a draft on one new file: one wins and every other is told what is held.
#[test]
fn drafts_begun_at_once_leave_one_whole_text() -> TestResult {
    let desk = Desk::new(TEXT.as_bytes())?;
    let (home, root): (&Path, &Path) = (&desk.home, &desk.root);
    let made: Vec<Result<DraftResult, String>> = std::thread::scope(|scope| {
        let each: Vec<_> = (0..16)
            .map(|n| {
                scope.spawn(move || {
                    let put = format!("// {n}\n");
                    let over = hash(TEXT.as_bytes());
                    let hash = hash([put.as_str(), TEXT].concat().as_bytes());
                    let (was, base) = (None, None);
                    let (at, cut) = (0, 0);
                    let ask = DraftAsk::Edit {
                        at,
                        cut,
                        put,
                        over,
                        hash,
                        was,
                        base,
                    };
                    answer(home, root, FILE, ask)
                })
            })
            .collect();
        each.into_iter()
            .map(|thread| thread.join().unwrap_or_else(|_| Err("panicked".to_owned())))
            .collect()
    });
    let made = made.into_iter().collect::<Result<Vec<_>, _>>()?;
    let won: Vec<&DraftResult> = made.iter().filter(|one| !one.stale).collect();
    assert_eq!(won.len(), 1);
    let held = desk.ask(DraftAsk::Open)?;
    assert_eq!(Some(&held.hash), won.first().map(|one| &one.hash));
    assert!(held.text.is_some_and(|text| text.ends_with(TEXT)));
    Ok(())
}

/// Another app typed on while this one threw the text away: those words are not what it threw.
#[test]
fn a_drop_never_takes_words_typed_since_it_was_asked() -> TestResult {
    let desk = Desk::new(TEXT.as_bytes())?;
    let (mut mac, mut phone) = (App::open(&desk), App::open(&desk));
    mac.type_over("limit", "mine");
    mac.settle(&desk);
    desk.put("theirs\n")?;
    for app in [&mut mac, &mut phone] {
        app.buffer.look();
        app.settle(&desk);
    }
    phone.type_over("mine", "mine_and_the_phones");
    phone.settle(&desk);
    mac.buffer.take_theirs(&mac.now);
    assert!(
        mac.buffer.clash().is_none(),
        "answered, so nothing is asked"
    );
    mac.settle(&desk);
    assert!(mac.now.contains("mine_and_the_phones"), "{}", mac.now);
    assert!(mac.buffer.clash().is_some(), "asked again");
    // Its own words typed before the ask goes, and an answer lost with the connection, ask again.
    mac.buffer.take_theirs(&mac.now);
    mac.type_over("phones", "phones_and_more");
    mac.settle(&desk);
    assert!(mac.now.contains("phones_and_more") && mac.buffer.clash().is_some());
    mac.buffer.take_theirs(&mac.now);
    let ask = mac.buffer.next(&mac.now).ok_or("a drop")?;
    desk.ask(ask)?;
    mac.buffer.lost();
    phone.buffer.look();
    phone.settle(&desk);
    phone.type_over("theirs", "typed after");
    phone.settle(&desk);
    mac.settle(&desk);
    assert_eq!(App::open(&desk).now, "typed after\n");
    Ok(())
}

/// Two answers in a row are lost, or an edit that was made answers with an error.
#[test]
fn an_edit_whose_answers_never_come_is_made_once() -> TestResult {
    for lost in [true, false] {
        let desk = Desk::new(TEXT.as_bytes())?;
        let mut app = App::open(&desk);
        for (from, to) in [("limit", "limit_one"), ("limit_one", "limit_one_two")] {
            app.type_over(from, to);
            let ask = app.buffer.next(&app.now).ok_or("an edit")?;
            if to == "limit_one" {
                desk.ask(ask)?;
            }
            match lost {
                true => app.buffer.lost(),
                false => {
                    let failed = Err("the draft was not kept: no space".to_owned());
                    app.buffer.answered(failed, &app.now);
                }
            }
        }
        app.settle(&desk);
        assert!(app.now.contains("fn limit_one_two()"), "{}", app.now);
        assert_eq!(app.now.matches("limit").count(), 1, "{}", app.now);
        assert_eq!(App::open(&desk).now, app.now, "lost={lost}");
    }
    Ok(())
}

/// Dies with a file that opens only once another app's replace of a whole folder is done, or with
/// a save seen half way shown as a clash.
#[test]
fn a_file_opens_beside_a_long_change_and_never_sees_half_a_save() -> TestResult {
    let desk = Desk::new(TEXT.as_bytes())?;
    let lock = drafts_dir(&desk.home).with_extension("lock");
    let asked = |ask: DraftAsk| {
        let (home, root) = (desk.home.clone(), desk.root.clone());
        let (seen, answered) = std::sync::mpsc::channel();
        crate::threads::spawn(move || {
            let _gone = seen.send(answer(&home, &root, FILE, ask));
        });
        answered
    };
    let long = std::time::Duration::from_secs(10);
    let held = yi_session::lock_file(&lock)?;
    for ask in [DraftAsk::Open, DraftAsk::Peek] {
        let seen = asked(ask).recv_timeout(long);
        let seen = seen.map_err(|_| "a look waited for the lock")??;
        assert_eq!(seen.text.as_deref(), Some(TEXT));
    }
    drop(held);
    let mut app = App::open(&desk);
    app.type_over("limit", "mine");
    app.settle(&desk);
    // The save has the lock, has written the file and has not dropped the draft.
    let held = yi_session::lock_file(&lock)?;
    desk.put(&app.now)?;
    let looked = asked(DraftAsk::Open);
    let early = looked.recv_timeout(std::time::Duration::from_millis(300));
    assert!(
        early.is_err(),
        "answered in the middle of a save: {early:?}"
    );
    std::fs::remove_dir_all(drafts_dir(&desk.home))?;
    drop(held);
    let seen = looked.recv_timeout(long)??;
    assert!(!seen.dirty && seen.text.as_deref() == Some(app.now.as_str()));
    Ok(())
}

/// The file was written and the draft not yet removed when the host died.
#[test]
fn a_save_that_landed_is_no_clash_with_itself() -> TestResult {
    let desk = Desk::new(TEXT.as_bytes())?;
    let mut app = App::open(&desk);
    app.type_over("limit", "mine");
    app.settle(&desk);
    desk.put(&app.now)?;
    app.buffer.save();
    app.settle(&desk);
    assert!(app.saved && app.buffer.clash().is_none());
    assert!(!App::open(&desk).buffer.dirty(&app.now));
    Ok(())
}

#[test]
fn words_in_a_folder_that_is_gone_are_still_there() -> TestResult {
    let desk = Desk::new(TEXT.as_bytes())?;
    let mut app = App::open(&desk);
    app.type_over("limit", "mine");
    app.settle(&desk);
    std::fs::remove_dir_all(desk.root.join("src"))?;
    let mut again = App::open(&desk);
    assert_eq!(again.now, app.now);
    assert!(
        again
            .buffer
            .clash()
            .is_some_and(|clash| clash.disk.is_none())
    );
    again.buffer.keep_mine();
    again.buffer.save();
    again.settle(&desk);
    assert_eq!(desk.file()?, app.now);
    Ok(())
}

/// The kept draft is gone from the host, so what is on screen is all there is.
#[test]
fn a_save_writes_what_is_on_screen_when_the_draft_is_gone() -> TestResult {
    for moved in [false, true] {
        let desk = Desk::new(TEXT.as_bytes())?;
        let mut app = App::open(&desk);
        app.type_over("limit", "mine");
        app.settle(&desk);
        std::fs::remove_dir_all(drafts_dir(&desk.home))?;
        if moved {
            desk.put("theirs\n")?;
        }
        app.buffer.save();
        app.settle(&desk);
        assert!(app.now.contains("fn mine()"), "{}", app.now);
        assert_eq!(app.saved, !moved);
        assert_eq!(
            app.buffer.clash().is_some(),
            moved,
            "a moved file is asked about"
        );
        let file = if moved { "theirs\n" } else { &app.now };
        assert_eq!(desk.file()?, file);
    }
    // With nothing typed, a save of a file that moved writes nothing and asks nothing.
    let desk = Desk::new(TEXT.as_bytes())?;
    let mut app = App::open(&desk);
    desk.put("theirs\n")?;
    app.buffer.save();
    app.settle(&desk);
    assert_eq!(
        (app.now.as_str(), desk.file()?),
        ("theirs\n", "theirs\n".to_owned())
    );
    assert!(app.buffer.clash().is_none());
    Ok(())
}

/// One app's half second holds two edits far apart, and the other typed between them.
#[test]
fn edits_that_cross_keep_every_line_whole() -> TestResult {
    let desk = Desk::new(b"one\ntwo\nthree\nfour\n")?;
    let (mut mac, mut phone) = (App::open(&desk), App::open(&desk));
    mac.type_over("one", "ONE");
    mac.type_over("three", "THREE");
    phone.type_over("two", "zwei 二");
    mac.settle(&desk);
    phone.settle(&desk);
    let lines: Vec<&str> = phone.now.lines().collect();
    for line in ["ONE", "THREE", "zwei 二", "four"] {
        assert!(lines.contains(&line), "{line}: {lines:?}");
    }
    Ok(())
}

/// What no call of the agent's may touch is not typed into either.
#[test]
fn the_folders_git_files_are_not_edited() -> TestResult {
    let desk = Desk::new(TEXT.as_bytes())?;
    let git = desk.root.join(".git");
    std::fs::create_dir_all(&git)?;
    std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n")?;
    std::fs::write(git.join("config"), "[core]\n")?;
    // A repository inside the folder keeps its own, however its folder is spelled.
    for folder in ["inner/.git", "other/.GIT"] {
        std::fs::create_dir_all(desk.root.join(folder))?;
        std::fs::write(desk.root.join(folder).join("config"), "[core]\n")?;
    }
    std::fs::write(desk.root.join(".gitignore"), "target\n")?;
    let over = hash(b"[core]\n");
    for path in [".git/config", "inner/.git/config", "other/.GIT/config"] {
        let edit = DraftAsk::Edit {
            at: 0,
            cut: 0,
            put: "x".to_owned(),
            over: over.clone(),
            hash: hash(b"x[core]\n"),
            was: None,
            base: None,
        };
        let save = DraftAsk::Save { hash: over.clone() };
        for ask in [DraftAsk::Open, edit, save] {
            let refused = answer(&desk.home, &desk.root, path, ask);
            let why = refused.err().ok_or(format!("{path} was taken"))?;
            assert!(why.contains("protected path"), "{path}: {why}");
        }
    }
    let open = answer(&desk.home, &desk.root, ".gitignore", DraftAsk::Open)?;
    assert_eq!(open.read_only, None, "only git's own folder is");
    Ok(())
}

/// A clash answered in one app, which moves neither the text nor the file, goes in the other.
#[test]
fn a_clash_settled_in_one_app_is_settled_in_the_other() -> TestResult {
    let desk = Desk::new(TEXT.as_bytes())?;
    let (mut mac, mut phone) = (App::open(&desk), App::open(&desk));
    mac.type_over("limit", "mine");
    mac.settle(&desk);
    desk.put("theirs\n")?;
    for app in [&mut mac, &mut phone] {
        app.buffer.look();
        app.settle(&desk);
        assert!(app.buffer.clash().is_some());
    }
    phone.buffer.keep_mine();
    phone.settle(&desk);
    mac.buffer.told(&changed(&desk.ask(DraftAsk::Open)?));
    mac.settle(&desk);
    assert!(mac.buffer.clash().is_none());
    assert!(mac.buffer.dirty(&mac.now), "still not saved");
    Ok(())
}

/// Typed while the file's text is on its way: over it, not gone with the words thrown away.
#[test]
fn words_typed_as_the_files_text_comes_are_kept_over_it() -> TestResult {
    let desk = Desk::new(TEXT.as_bytes())?;
    let mut app = App::open(&desk);
    app.type_over("limit", "mine");
    app.settle(&desk);
    let theirs = format!("// yi’s\n{TEXT}");
    desk.put(&theirs)?;
    app.buffer.look();
    app.settle(&desk);
    app.buffer.take_theirs(&app.now);
    let ask = app.buffer.next(&app.now).ok_or("a drop")?;
    let gone = desk.ask(ask)?;
    app.now.push_str("// typed meanwhile é\n");
    let answered = app.buffer.answered(Ok(gone), &app.now);
    app.now = answered.replace.unwrap_or(app.now);
    app.settle(&desk);
    assert_eq!(app.now, format!("{theirs}// typed meanwhile é\n"));
    assert_eq!(App::open(&desk).now, app.now, "and the host has them");
    Ok(())
}

/// The first words typed into a file that is deleted, or stops being text, as they are typed.
#[test]
fn the_first_words_typed_as_a_file_vanishes_are_not_lost() -> TestResult {
    for bytes in [None, Some([0xff, 0xfe, 0x00])] {
        let desk = Desk::new(TEXT.as_bytes())?;
        let mut app = App::open(&desk);
        match bytes {
            None => std::fs::remove_file(desk.root.join(FILE))?,
            Some(bytes) => std::fs::write(desk.root.join(FILE), bytes)?,
        }
        app.buffer.look();
        let ask = app.buffer.next(&app.now).ok_or("a look")?;
        let stands = desk.ask(ask)?;
        app.type_over("limit", "mine");
        app.buffer.answered(Ok(stands), &app.now);
        app.settle(&desk);
        assert!(app.now.contains("fn mine()"), "{bytes:?}: {}", app.now);
        assert!(app.buffer.dirty(&app.now), "{bytes:?}");
        match bytes {
            None => assert_eq!(App::open(&desk).now, app.now, "the host has them"),
            Some(_) => assert!(
                app.refused.is_some(),
                "said, since the host cannot take them"
            ),
        }
    }
    Ok(())
}

/// Yi's write is not heard of yet, and changes as many bytes as the person's own edit cuts.
#[test]
fn an_edit_is_made_only_on_the_text_it_was_typed_over() -> TestResult {
    let desk = Desk::new(b"limit = 10\n")?;
    let mut app = App::open(&desk);
    desk.put("limit = 12\n")?;
    app.type_over("10", "15");
    app.buffer.save();
    app.settle(&desk);
    assert_eq!(desk.file()?, "limit = 12\n", "nothing was overwritten");
    assert!(app.buffer.clash().is_some());
    // And of two apps typing at one place, neither replaces the other's words unseen.
    let desk = Desk::new(b"say foo\n")?;
    let (mut mac, mut phone) = (App::open(&desk), App::open(&desk));
    phone.type_over("foo", "bar");
    phone.settle(&desk);
    mac.type_over("foo", "mine");
    mac.settle(&desk);
    assert!(
        mac.now.contains("bar") && mac.now.contains("mine"),
        "{}",
        mac.now
    );
    Ok(())
}

/// The person's line is asked back after another app began a draft on the file Yi changed.
#[test]
fn a_line_yi_changed_is_not_undone_by_words_typed_before_it_was_seen() -> TestResult {
    let desk = Desk::new(b"a\nb\nc\nd\n")?;
    let mut mac = App::open(&desk);
    desk.put("yi\nb\nc\nd\n")?;
    mac.type_over("b\n", "bmine\n");
    let ask = mac.buffer.next(&mac.now).ok_or("an edit")?;
    mac.buffer.answered(desk.ask(ask), &mac.now);
    mac.buffer.next(&mac.now).ok_or("the edit again")?;
    mac.buffer.lost();
    let mut phone = App::open(&desk);
    phone.type_over("d\n", "dphone\n");
    phone.settle(&desk);
    mac.settle(&desk);
    assert_eq!(mac.now, "yi\nbmine\nc\ndphone\n");
    Ok(())
}

/// The host made the edit whose answer was lost: what was typed since goes over it once.
#[test]
fn a_lost_answer_on_a_changed_file_doubles_no_line() -> TestResult {
    let desk = Desk::new(b"a\nb\n")?;
    let mut app = App::open(&desk);
    desk.put("yi\nb\n")?;
    app.type_over("b\n", "bmine\n");
    let ask = app.buffer.next(&app.now).ok_or("an edit")?;
    app.buffer.answered(desk.ask(ask), &app.now);
    desk.ask(app.buffer.next(&app.now).ok_or("the edit again")?)?;
    app.buffer.lost();
    app.type_over("bmine", "bmine more");
    app.settle(&desk);
    assert_eq!(app.now, "a\nbmine more\n");
    assert!(app.buffer.clash().is_some());
    Ok(())
}

/// Words another app typed were taken in once; the next merge starts from them, not from the file.
#[test]
fn a_second_merge_doubles_no_line() -> TestResult {
    let desk = Desk::new(b"a\nb\n")?;
    let mut mac = App::open(&desk);
    desk.put("yi\nb\n")?;
    mac.type_over("b\n", "bmine\n");
    let ask = mac.buffer.next(&mac.now).ok_or("an edit")?;
    mac.buffer.answered(desk.ask(ask), &mac.now);
    // Back to what the file says, which another app is typing over.
    mac.now = "yi\nb\n".to_owned();
    let mut phone = App::open(&desk);
    phone.type_over("yi", "yi phone");
    phone.settle(&desk);
    mac.buffer.look();
    mac.settle(&desk);
    assert_eq!(mac.now, "yi phone\nb\n");
    mac.type_over("b\n", "b mac\n");
    phone.type_over("yi phone", "yi phone two");
    phone.settle(&desk);
    mac.settle(&desk);
    assert_eq!(mac.now, "yi phone two\nb mac\n");
    Ok(())
}

/// A file of both endings loses its one `\n` line, and is then all `\r\n`.
#[test]
fn a_file_that_becomes_all_crlf_keeps_single_returns() -> TestResult {
    let desk = Desk::new(b"a\r\nb\n")?;
    let mut app = App::open(&desk);
    for (from, to) in [("b\n", ""), ("\r\n", "\r\nx")] {
        app.type_over(from, to);
        app.buffer.save();
        app.settle(&desk);
    }
    assert_eq!(desk.file()?, "a\r\nx");
    Ok(())
}

/// Both apps show the clash; one takes the file's text as the other keeps its own.
#[test]
fn keeping_mine_after_another_app_dropped_it_keeps_the_words() -> TestResult {
    let desk = Desk::new(TEXT.as_bytes())?;
    let mut mac = App::open(&desk);
    mac.type_over("limit", "mine");
    mac.settle(&desk);
    let mut phone = App::open(&desk);
    desk.put("theirs\n")?;
    for app in [&mut mac, &mut phone] {
        app.buffer.look();
        app.settle(&desk);
    }
    phone.buffer.take_theirs(&phone.now);
    phone.settle(&desk);
    mac.buffer.keep_mine();
    mac.settle(&desk);
    assert!(mac.now.contains("fn mine()"), "{}", mac.now);
    assert_eq!(App::open(&desk).now, mac.now, "and the host has them again");
    Ok(())
}

/// Numbers that look random and are the same each run (xorshift).
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % 1_000_003).unwrap_or(0) % sides
    }

    /// `text` with `word` put in at a place that cuts no other word.
    fn put(&mut self, text: &str, word: &str) -> String {
        let mut inside = false;
        let mut places = vec![text.len()];
        for (at, c) in text.char_indices() {
            if !inside {
                places.push(at);
            }
            inside = c == '<' || inside && c != '>';
        }
        let at = places.get(self.roll(places.len())).copied().unwrap_or(0);
        let (head, tail) = text.split_at(at);
        format!("{head}{word}{tail}")
    }
}

/// Two apps typing and saving while something else writes the file, with asks lost on the way:
/// no order of these loses a word, and none writes over a change nobody was shown.
#[test]
fn no_order_of_two_apps_and_a_write_loses_a_word() -> TestResult {
    for seed in 1..=40_u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let desk = Desk::new(b"p\nq\nr\ns\n")?;
        let mut apps = [App::open(&desk), App::open(&desk)];
        let (mut typed, mut written, mut seen) = (Vec::new(), Vec::new(), Vec::new());
        for step in 0..60 {
            let (quiet, before) = (step >= 20, desk.file()?);
            let app = apps.get_mut(if quiet { step % 2 } else { dice.roll(2) });
            let app = app.ok_or("an app")?;
            match if quiet { 9 } else { dice.roll(9) } {
                0..=2 => {
                    let word = format!("<{step}>");
                    app.now = dice.put(&app.now, &word);
                    typed.push(word);
                }
                3 => {
                    let word = format!("<yi{step}>");
                    desk.put(&dice.put(&before, &word))?;
                    written.push(word);
                    continue;
                }
                4 => app.buffer.save(),
                5 => {
                    if let Some(text) = app.buffer.clash().and_then(|clash| clash.text.clone()) {
                        seen.push(text);
                        app.buffer.keep_mine();
                    }
                }
                6 => {
                    if let Some(ask) = app.buffer.next(&app.now) {
                        if dice.roll(2) == 0 {
                            _ = desk.ask(ask);
                        }
                        app.buffer.lost();
                    }
                }
                _ => {
                    app.buffer.told(&changed(&desk.ask(DraftAsk::Open)?));
                    app.settle(&desk);
                }
            }
            let after = desk.file()?;
            for word in &written {
                let gone = before.contains(word) && !after.contains(word);
                let shown = seen.iter().any(|text| text.contains(word));
                assert!(
                    !gone || shown,
                    "seed {seed}: {word} was written over: {after}"
                );
            }
        }
        let [mac, phone] = &apps;
        assert_eq!(mac.now, phone.now, "seed {seed}");
        // Words saved by one app and then kept over by the other were on its clash bar.
        let left = [mac.now.clone(), desk.file()?, seen.concat()].concat();
        for word in &typed {
            assert!(left.contains(word), "seed {seed}: {word} is lost: {left}");
        }
    }
    Ok(())
}
