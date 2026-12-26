//! Clashes settled end to end over real folders: git's own merge is what the pieces are held to,
//! and the file, the branch and the project folder are what a test reads at the end.
use std::error::Error;
use std::path::{Path, PathBuf};

use yi_runtime::draft::{answer, bring, drafts_dir, settle};
use yi_runtime::lane::stage::git_version;
use yi_types::draft::{DraftAsk, DraftResult, MAX_DRAFT, Splice, hash};
use yi_types::settle::{
    BringAsk, BringResult, By, Piece, SettleAsk, SettleResult, Side, WHOLE, id_of, left, spots,
    text_of,
};

use crate::git_lane::git;
use crate::scratch::Scratch;
use crate::settle_writes::merge;

pub(crate) type TestResult = Result<(), Box<dyn Error>>;

pub(crate) const FILE: &str = "src/rate_limit.rs";
const WAS: &str = "// 日本\nconst LIMIT: u32 = 20;\nconst WINDOW: u32 = 60;\n\nfn naïve() {\n    None => 1,\n}\n\nfn last() {}\n";

/// Mine moves the limit and the arm; theirs moves both elsewhere and adds a line at the end.
fn mine() -> String {
    WAS.replace("= 20", "= 30").replace("=> 1", "=> 2 /* é */")
}

fn theirs() -> String {
    let moved = WAS.replace("= 20", "= 25").replace("=> 1", "=> 3");
    moved.replace("fn last() {}\n", "fn last() {}\nfn more() {}\n")
}

pub(crate) struct Desk {
    pub(crate) home: PathBuf,
    pub(crate) root: PathBuf,
    _dir: Scratch,
}

impl Desk {
    /// A folder git does not know, with `was` in the file.
    fn new(was: &str) -> Result<Self, Box<dyn Error>> {
        let dir = Scratch::new("yi-settle")?;
        let (home, root) = (dir.join("home"), dir.join("folder"));
        std::fs::create_dir_all(root.join("src"))?;
        std::fs::create_dir_all(&home)?;
        std::fs::write(root.join(FILE), was)?;
        Ok(Self {
            home,
            root,
            _dir: dir,
        })
    }

    /// `mine` typed over `was`, then `theirs` written under it.
    pub(crate) fn clash(was: &str, mine: &str, theirs: &str) -> Result<Self, Box<dyn Error>> {
        let desk = Self::new(was)?;
        desk.type_text(mine)?;
        desk.put(theirs)?;
        Ok(desk)
    }

    /// `mine` typed over a file whose text the host no longer has, `theirs` there now.
    fn unknown(mine: &str, theirs: &str) -> Result<Self, Box<dyn Error>> {
        let desk = Self::new(theirs)?;
        desk.ask(DraftAsk::Edit {
            at: 0,
            cut: theirs.len(),
            put: mine.to_owned(),
            over: hash(theirs.as_bytes()),
            hash: hash(mine.as_bytes()),
            was: Some("not the text of that file\n".to_owned()),
            base: Some(hash(WAS.as_bytes())),
        })?;
        Ok(desk)
    }

    pub(crate) fn put(&self, text: &str) -> std::io::Result<()> {
        std::fs::write(self.root.join(FILE), text)
    }

    pub(crate) fn file(&self) -> std::io::Result<String> {
        std::fs::read_to_string(self.root.join(FILE))
    }

    fn ask(&self, ask: DraftAsk) -> Result<DraftResult, String> {
        answer(&self.home, &self.root, FILE, ask)
    }

    pub(crate) fn type_text(&self, text: &str) -> Result<DraftResult, String> {
        type_into(&self.home, &self.root, FILE, text)
    }

    pub(crate) fn settle(&self, ask: SettleAsk) -> Result<SettleResult, String> {
        settle(&self.home, &self.root, FILE, ask).map(|(result, _)| result)
    }

    pub(crate) fn start(&self) -> Result<SettleResult, String> {
        self.settle(SettleAsk::Start { again: false })
    }

    pub(crate) fn pick(&self, id: &str, side: Side) -> Result<SettleResult, String> {
        self.settle(pick(id, side, None))
    }

    pub(crate) fn save(&self) -> Result<DraftResult, String> {
        let hash = self.ask(DraftAsk::Open)?.hash;
        self.ask(DraftAsk::Save { hash })
    }
}

pub(crate) fn type_into(
    home: &Path,
    root: &Path,
    file: &str,
    text: &str,
) -> Result<DraftResult, String> {
    let held = answer(home, root, file, DraftAsk::Open)?;
    let now = held.text.unwrap_or_default();
    let Splice { at, cut, put } = Splice::between(&now, text);
    let ask = DraftAsk::Edit {
        at,
        cut,
        put,
        over: held.hash,
        hash: hash(text.as_bytes()),
        was: None,
        base: None,
    };
    let done = answer(home, root, file, ask)?;
    match done.stale {
        true => Err("the edit was stale".to_owned()),
        false => Ok(done),
    }
}

pub(crate) fn pick(id: &str, side: Side, text: Option<&str>) -> SettleAsk {
    SettleAsk::Pick {
        id: id.to_owned(),
        side,
        text: text.map(str::to_owned),
        saw: None,
    }
}

pub(crate) fn clashes(result: &SettleResult) -> Vec<String> {
    let pieces = &result.pieces;
    pieces
        .iter()
        .filter_map(|piece| id_of(pieces, piece))
        .collect()
}

pub(crate) fn first(result: &SettleResult) -> Result<String, Box<dyn Error>> {
    Ok(clashes(result).into_iter().next().ok_or("no clash")?)
}

/// As `git merge-file --diff3` prints a merge, so the two can be held to each other.
fn printed(pieces: &[Piece]) -> String {
    let mut out = String::new();
    for piece in pieces {
        match piece.sides.as_ref().filter(|_| piece.is_open()) {
            Some(s) => {
                out.push_str(&format!("<<<<<<< a\n{}||||||| b\n{}", s.yours, s.was));
                out.push_str(&format!("=======\n{}>>>>>>> c\n", s.theirs));
            }
            None => out.push_str(&piece.now),
        }
    }
    out
}

fn git_says(dir: &Path, texts: [&str; 3]) -> Result<String, Box<dyn Error>> {
    for (name, text) in ["a", "b", "c"].into_iter().zip(texts) {
        std::fs::write(dir.join(name), text)?;
    }
    let out = yi_tools::keyless_command("git")
        .args(["merge-file", "-p", "--diff3", "-L", "a", "-L", "b"])
        .args(["-L", "c", "a", "b", "c"])
        .current_dir(dir)
        .output()?;
    Ok(String::from_utf8(out.stdout)?)
}

/// A few edits to `lines` as a seed gives them, so a red case is the same on every machine.
fn edited(lines: &[String], next: &mut impl FnMut(usize) -> usize) -> Vec<String> {
    let mut lines = lines.to_vec();
    for _ in 0..next(4) {
        let at = next(lines.len().max(1));
        let word = format!("w{}\n", next(9));
        match next(3) {
            0 if at < lines.len() => _ = lines.remove(at),
            1 if at < lines.len() => lines[at] = word,
            _ => lines.insert(at.min(lines.len()), word),
        }
    }
    lines
}

/// Dies with a merge that is not git's: a line taken from the wrong side, a clash missed, or two
/// changes that touch merged as if they did not.
#[test]
fn the_pieces_are_the_merge_git_makes() -> TestResult {
    let mut seed = 7_u64;
    let mut next = |below: usize| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from((seed >> 33) % below.max(1) as u64).unwrap_or(0)
    };
    let mut clashed = 0;
    for case in 0..80 {
        // Repeated lines, since they are what two diffs line up differently.
        let was: Vec<String> = (0..12).map(|_| format!("w{}\n", next(9))).collect();
        // Every fourth case has the other side start from mine, so both made some changes alike.
        let mine = edited(&was, &mut next);
        let theirs = edited(if case % 4 == 0 { &mine } else { &was }, &mut next);
        let texts = [mine.concat(), was.concat(), theirs.concat()];
        let [mine, was, theirs] = [&texts[0], &texts[1], &texts[2]];
        if mine == was || theirs == was || mine == theirs {
            continue;
        }
        let desk = Desk::clash(was, mine, theirs)?;
        let result = desk.start()?;
        clashed += clashes(&result).len();
        let git = git_says(&desk.home, [mine, was, theirs])?;
        assert_eq!(
            printed(&result.pieces),
            git,
            "case {case}\nwas:\n{was}\nmine:\n{mine}\ntheirs:\n{theirs}"
        );
    }
    assert!(clashed > 10, "the cases clash: {clashed}");
    Ok(())
}

/// Dies with a change that did not clash asked about or not named, or a save before every clash
/// is settled, or one after that writes another text than the screen's.
#[test]
fn each_clash_is_settled_and_the_result_is_what_is_saved() -> TestResult {
    let desk = Desk::clash(WAS, &mine(), &theirs())?;
    let begun = desk.start()?;
    let changed: Vec<_> = spots(&begun.pieces)
        .iter()
        .map(|spot| (spot.piece.by.clone(), spot.lines.clone()))
        .collect();
    let expected = [(By::Clash, 1..2), (By::Clash, 5..6), (By::Theirs, 9..10)];
    assert_eq!(changed, expected.map(|(by, lines)| (Some(by), lines)));
    let ids = clashes(&begun);
    let held = desk.save()?;
    assert_ne!(
        held.base, held.disk,
        "a save before the end finds a changed file"
    );
    assert_eq!(desk.file()?, theirs());
    let one = desk.pick(&ids[0], Side::Both)?;
    assert_eq!(left(&one.pieces), 1);
    assert_ne!(desk.save()?.base, held.disk);
    let own = pick(&ids[1], Side::Own, Some("    None => 4, // 語\n"));
    let done = desk.settle(own)?;
    assert_eq!(left(&done.pieces), 0);
    let want = theirs()
        .replace(
            "const LIMIT: u32 = 25;",
            "const LIMIT: u32 = 30;\nconst LIMIT: u32 = 25;",
        )
        .replace("    None => 3,\n", "    None => 4, // 語\n");
    assert_eq!(desk.file()?, theirs(), "nothing is written before the save");
    let saved = desk.save()?;
    assert_eq!(saved.base, saved.disk);
    assert_eq!(desk.file()?, want);
    assert_eq!(std::fs::read_dir(drafts_dir(&desk.home))?.count(), 0);
    Ok(())
}

/// Dies with an answer that cannot be changed, or "Start again" that leaves one given.
#[test]
fn an_answer_is_changed_and_all_of_them_are_taken_back() -> TestResult {
    let desk = Desk::clash(WAS, &mine(), &theirs())?;
    let ids = clashes(&desk.start()?);
    desk.pick(&ids[0], Side::Theirs)?;
    desk.pick(&ids[1], Side::Theirs)?;
    let other = desk.pick(&ids[0], Side::Yours)?;
    assert!(text_of(&other.pieces).contains("= 30"));
    desk.type_text("all of it thrown away\n")?;
    let again = desk.settle(SettleAsk::Start { again: true })?;
    assert_eq!(clashes(&again), ids);
    assert_eq!(left(&again.pieces), 2);
    assert_eq!(desk.ask(DraftAsk::Open)?.text, Some(text_of(&again.pieces)));
    Ok(())
}

/// Dies with an answer or typed words lost when the file moves while it is being settled, whether
/// the move is beside the settled clash or on it.
#[test]
fn a_file_that_moves_again_keeps_the_answers_given() -> TestResult {
    let desk = Desk::clash(WAS, &mine(), &theirs())?;
    let ids = clashes(&desk.start()?);
    let own = "    None => 9, // mine and yours\n";
    desk.settle(pick(&ids[1], Side::Own, Some(own)))?;
    desk.put(&theirs().replace("WINDOW: u32 = 60", "WINDOW: u32 = 61"))?;
    let moved = desk.start()?;
    assert!(moved.moved);
    let text = text_of(&moved.pieces);
    assert!(text.contains(own) && text.contains("fn more()"), "{text}");
    assert_eq!(left(&moved.pieces), 1, "{:?}", moved.pieces);
    // Now the settled lines themselves move: the answer is the person's own change to them.
    desk.put(&theirs().replace("=> 3", "=> 33"))?;
    let on = desk.start()?;
    let clash = spots(&on.pieces);
    let clash = clash.iter().find(|spot| spot.sides.yours == own);
    let clash = clash.ok_or("the answer is not one of the sides")?;
    assert!(clash.piece.is_open());
    assert_eq!(clash.sides.theirs, "    None => 33,\n");
    Ok(())
}

/// Dies with two apps answering two clashes at once where one answer wins, or an answer to a
/// clash that is gone landing on another.
#[test]
fn two_apps_settle_one_file_at_once() -> TestResult {
    let desk = Desk::clash(WAS, &mine(), &theirs())?;
    let ids = clashes(&desk.start()?);
    let answers = std::thread::scope(|scope| {
        let asks = ids.iter().map(|id| {
            let desk = &desk;
            scope.spawn(move || desk.pick(id, Side::Theirs))
        });
        let asks: Vec<_> = asks.collect();
        asks.into_iter().map(|ask| ask.join()).collect::<Vec<_>>()
    });
    for answer in answers {
        assert!(!answer.map_err(|_| "a thread died")??.stale);
    }
    assert_eq!(left(&desk.start()?.pieces), 0);
    desk.put(&theirs().replace("= 25", "= 26"))?;
    let gone = desk.pick(&ids[0], Side::Yours)?;
    assert!(gone.stale, "the clash named is not the one there now");
    Ok(())
}

/// Dies with words typed into the result refused, or typing in an open clash counted as an answer.
#[test]
fn the_result_is_typed_into() -> TestResult {
    let desk = Desk::clash(WAS, &mine(), &theirs())?;
    let ids = clashes(&desk.start()?);
    desk.pick(&ids[0], Side::Yours)?;
    let text = desk.ask(DraftAsk::Open)?.text.ok_or("no text")?;
    desk.type_text(&text.replace("= 30", "= 35").replace("naïve", "naïf"))?;
    let result = desk.start()?;
    assert_eq!(left(&result.pieces), 1);
    let text = text_of(&result.pieces);
    assert!(text.contains("= 35") && text.contains("fn naïf"), "{text}");
    desk.type_text(&text.replace("=> 2 /* é */", "=> 8"))?;
    let result = desk.start()?;
    assert_eq!(left(&result.pieces), 1, "still a question");
    let open = spots(&result.pieces)
        .into_iter()
        .find(|s| s.piece.is_open());
    assert_eq!(open.ok_or("no clash")?.sides.yours, "    None => 8,\n");
    Ok(())
}

/// Dies with user text read as git's: marker lines of every length, `@@` rows and `\` rows.
#[test]
fn text_that_looks_like_a_merge_is_only_text() -> TestResult {
    let was = "<<<<<<< a\n=======\n>>>>>>> b\n@@ -1 +1 @@\n\\ No newline at end of file\nend\n";
    let mine = was.replace("=======\n", "<<<<<<<<<<<<<<<\n||||||| was\n");
    let theirs = was
        .replace("=======\n", "=======\n@@ -1 +1 @@\n")
        .replace("end\n", "fin\n");
    let desk = Desk::clash(was, &mine, &theirs)?;
    let begun = desk.start()?;
    let id = first(&begun)?;
    assert_eq!(clashes(&begun).len(), 1, "{:?}", begun.pieces);
    desk.pick(&id, Side::Both)?;
    desk.save()?;
    let both = "<<<<<<<<<<<<<<<\n||||||| was\n=======\n@@ -1 +1 @@\n";
    let want = was.replace("=======\n", both).replace("end\n", "fin\n");
    assert_eq!(desk.file()?, want);
    Ok(())
}

/// Dies with a line end or a missing last one changed that nobody changed, or two sides joined
/// on one line.
#[test]
fn line_ends_and_a_missing_last_one_are_kept() -> TestResult {
    let crlf = |text: &str| text.replace('\n', "\r\n");
    let desk = Desk::clash(&crlf(WAS), &mine(), &crlf(&theirs()))?;
    for id in clashes(&desk.start()?) {
        desk.pick(&id, Side::Theirs)?;
    }
    desk.save()?;
    assert_eq!(desk.file()?, crlf(&theirs()));

    let mixed = crlf(&theirs()).replace("60;\r\n\r\n", "60;\r\n\n");
    let desk = Desk::clash(&crlf(WAS), &mine(), &mixed)?;
    let begun = desk.start()?;
    assert_eq!(clashes(&begun).len(), 2, "{:?}", begun.pieces);
    for id in clashes(&begun) {
        desk.pick(&id, Side::Yours)?;
    }
    desk.save()?;
    let want = mixed
        .replace("= 25", "= 30")
        .replace("=> 3", "=> 2 /* é */");
    assert_eq!(desk.file()?, want, "only the settled lines moved");

    let desk = Desk::clash("a\nb", "a\nmine", "a\ntheirs")?;
    desk.pick(&first(&desk.start()?)?, Side::Both)?;
    desk.save()?;
    assert_eq!(desk.file()?, "a\nmine\ntheirs");
    Ok(())
}

/// Dies with a file whose beginning is not known merged as if it were: what one side added would
/// be taken in, or taken out, without a question.
#[test]
fn with_no_known_beginning_every_difference_is_asked() -> TestResult {
    let desk = Desk::unknown(&mine(), &theirs())?;
    let begun = desk.start()?;
    assert!(begun.unknown);
    assert_eq!(clashes(&begun).len(), 3, "{:?}", begun.pieces);
    assert_eq!(text_of(&begun.pieces), mine());
    Ok(())
}

/// Dies with a file that is gone, or is no text now, merged by its lines, or with either whole
/// choice doing the other's work.
#[test]
fn a_gone_or_binary_file_is_settled_whole() -> TestResult {
    let desk = Desk::clash(WAS, &mine(), "x")?;
    std::fs::remove_file(desk.root.join(FILE))?;
    let whole = desk.start()?.whole.ok_or("not a whole choice")?;
    assert_eq!((whole.yours.text, whole.theirs.bytes), (Some(mine()), None));
    desk.pick(WHOLE, Side::Yours)?;
    desk.save()?;
    assert_eq!(desk.file()?, mine());

    desk.type_text(WAS)?;
    std::fs::write(desk.root.join(FILE), [0_u8, 159, 146, 150])?;
    let whole = desk.start()?.whole.ok_or("not a whole choice")?;
    assert_eq!((whole.theirs.bytes, whole.theirs.text), (Some(4), None));
    let refused = desk.pick(WHOLE, Side::Yours);
    assert!(refused.is_err_and(|why| why.contains("not UTF-8")));
    desk.pick(WHOLE, Side::Theirs)?;
    assert!(!desk.ask(DraftAsk::Open)?.dirty);
    assert_eq!(std::fs::read(desk.root.join(FILE))?.len(), 4);
    Ok(())
}

/// Dies with a limit that lets a text past it be kept, or refuses one that just fits.
#[test]
fn both_sides_fit_up_to_the_limit() -> TestResult {
    for over in [0, 1] {
        let half = MAX_DRAFT / 2;
        let mine = format!("{}\n", "é".repeat(half / 2 - 1)) + "m";
        let theirs = "t".repeat(MAX_DRAFT - mine.len() - 1 + over);
        let desk = Desk::clash("was", &mine, &theirs)?;
        let picked = desk.pick(&first(&desk.start()?)?, Side::Both);
        match over {
            0 => assert_eq!(text_of(&picked?.pieces).len(), MAX_DRAFT),
            _ => {
                let why = picked.err().ok_or("one past the limit was kept")?;
                assert!(
                    why.contains(&format!("one past {MAX_DRAFT} bytes")),
                    "{why}"
                );
                assert_eq!(left(&desk.start()?.pieces), 1);
            }
        }
    }
    Ok(())
}

/// A project on main and a session's own copy of it on `yi/`, both changed since they parted.
pub(crate) struct Repo {
    pub(crate) home: PathBuf,
    pub(crate) project: PathBuf,
    pub(crate) lane: PathBuf,
    _dir: Scratch,
}

const BLOB: &[u8] = &[0, 1, 2, 200];

impl Repo {
    /// A project whose first commit is `base`'s, changed by the session and then by main.
    pub(crate) fn of(
        base: impl Fn(&Path) -> TestResult,
        yours: impl Fn(&Path) -> TestResult,
        theirs: impl Fn(&Path) -> TestResult,
    ) -> Result<Self, Box<dyn Error>> {
        let dir = Scratch::new("yi-bring")?;
        let [home, project, lane] = ["home", "project", "lane"].map(|name| dir.join(name));
        std::fs::create_dir_all(&project)?;
        std::fs::create_dir_all(&home)?;
        let repo = Self {
            home,
            project,
            lane,
            _dir: dir,
        };
        let at = repo.project.clone();
        git(&at, &["init", "-q", "-b", "main"])?;
        git(&at, &["config", "user.name", "t"])?;
        git(&at, &["config", "user.email", "t@example.invalid"])?;
        base(&at)?;
        repo.commit(&at, "base")?;
        let lane = repo.lane.to_str().ok_or("a path that is not text")?;
        git(&at, &["worktree", "add", "-q", "-b", "yi/0f3e", lane])?;
        yours(&repo.lane)?;
        repo.commit(&repo.lane, "the session's work")?;
        theirs(&at)?;
        repo.commit(&at, "main's work")?;
        Ok(repo)
    }

    pub(crate) fn new() -> Result<Self, Box<dyn Error>> {
        let write = |at: &Path, files: &[(&str, &str)]| -> TestResult {
            files
                .iter()
                .try_for_each(|(name, text)| std::fs::write(at.join(name), text))?;
            Ok(())
        };
        Self::of(
            |at| {
                std::fs::create_dir_all(at.join("src"))?;
                std::fs::write(at.join("logo.bin"), BLOB)?;
                write(
                    at,
                    &[(FILE, WAS), ("calm.txt", "calm\n"), ("gone.txt", "one\n")],
                )
            },
            |at| write(at, &[(FILE, &mine())]),
            |at| write(at, &[(FILE, &theirs()), ("calm.txt", "calmer\n")]),
        )
    }

    /// The same, clashing in a binary file and in one main removed too.
    fn whole() -> Result<Self, Box<dyn Error>> {
        let repo = Self::new()?;
        std::fs::write(repo.lane.join("logo.bin"), [BLOB, &[1]].concat())?;
        std::fs::write(repo.lane.join("gone.txt"), "two\n")?;
        repo.commit(&repo.lane, "more")?;
        std::fs::write(repo.project.join("logo.bin"), [BLOB, &[2, 2]].concat())?;
        std::fs::remove_file(repo.project.join("gone.txt"))?;
        repo.commit(&repo.project, "more on main")?;
        Ok(repo)
    }

    pub(crate) fn commit(&self, at: &Path, subject: &str) -> TestResult {
        git(at, &["add", "-A"])?;
        git(at, &["commit", "-q", "-m", subject])?;
        Ok(())
    }

    pub(crate) fn bring(&self, ask: BringAsk) -> Result<BringResult, String> {
        bring(&self.home, &self.lane, ask)
    }

    pub(crate) fn settle(&self, path: &str, ask: SettleAsk) -> Result<SettleResult, String> {
        settle(&self.home, &self.lane, path, ask).map(|(result, _)| result)
    }

    pub(crate) fn all(&self, path: &str, side: &Side) -> TestResult {
        let begun = self.settle(path, SettleAsk::Start { again: false })?;
        for id in clashes(&begun) {
            self.settle(path, pick(&id, side.clone(), None))?;
        }
        Ok(())
    }

    /// The commit the session's copy is on.
    pub(crate) fn seen_head(&self) -> Result<String, Box<dyn Error>> {
        git(&self.lane, &["rev-parse", "HEAD"])
    }

    /// Everything git and a person can see of a folder: where it stands, what differs, its files.
    pub(crate) fn seen(&self, at: &Path) -> Result<Vec<String>, Box<dyn Error>> {
        let head = git(at, &["rev-parse", "HEAD"])?;
        let status = git(at, &["status", "--porcelain=v2", "--branch", "--ignored"])?;
        let dir = git(at, &["rev-parse", "--absolute-git-dir"])?;
        let merging = Path::new(dir.trim()).join("MERGE_HEAD").exists();
        let text = std::fs::read_to_string(at.join(FILE))?;
        Ok(vec![head, status, merging.to_string(), text])
    }
}

/// Main is brought in by git 2.38 and a forge runner has 2.34: where git cannot, each of these
/// tests asserts the refusal, before a press and after it, instead of returning green.
pub(crate) fn brings(repo: &Repo) -> Result<bool, Box<dyn Error>> {
    let version = git(&repo.lane, &["--version"])?;
    let (major, minor) = git_version(&version).ok_or(version)?;
    if (major, minor) >= (2, 38) {
        return Ok(true);
    }
    if std::fs::read(crate::support::real_git()?)?.starts_with(b"#!") {
        return Err("another test's git is on PATH: run these with nextest".into());
    }
    refused_for_age(repo, &format!("{major}.{minor}"))?;
    Ok(false)
}

fn too_old(has: &str) -> String {
    format!(
        "Bringing main into this chat needs git 2.38 or newer, and the computer Yi runs on has {has}. Update git there, or ask the agent to merge main into this chat."
    )
}

fn refused_for_age(repo: &Repo, has: &str) -> TestResult {
    let before = git(&repo.lane, &["status", "--porcelain=v2", "--branch"])?;
    for ask in [BringAsk::Look, BringAsk::Start] {
        let told = repo.bring(ask)?;
        assert!(told.old_git && !told.active, "{told:?}");
        assert_eq!(told.refused, Some(too_old(has)));
    }
    assert_eq!(
        git(&repo.lane, &["status", "--porcelain=v2", "--branch"])?,
        before
    );
    Ok(())
}

/// Runs the test `name` again in a process of its own, whose git is 2.34 while a file `old` stands
/// beside it. That process gets the folder of both; no other test's git changes.
fn on_an_old_git(name: &str) -> Result<Option<PathBuf>, Box<dyn Error>> {
    if let Some(dir) = std::env::var_os("OLD_GIT_TEST") {
        return Ok(Some(dir.into()));
    }
    let dir = Scratch::new("yi-old-git")?;
    let script = format!(
        "[ -e '{}/old' ] && case \"$*\" in *--version) echo 'git version 2.34.1'; exit 0;; *--write-tree*) echo 'usage: git merge-tree <base-tree> <branch1> <branch2>' >&2; exit 129;; *ls-tree*--format*) exit 129;; esac",
        dir.display()
    );
    let path = crate::support::stand_in_git(&dir, &script)?;
    let again = yi_tools::command(std::env::current_exe()?)
        .args(["--exact", name, "--nocapture"])
        .env("PATH", path)
        .env("OLD_GIT_TEST", &*dir)
        .output()?;
    let said = [again.stdout, again.stderr].map(|out| String::from_utf8_lossy(&out).into_owned());
    assert!(
        again.status.success() && said[0].contains("1 passed"),
        "{said:?}"
    );
    Ok(None)
}

/// Dies with an old git said to be something else, or not until main is asked for.
#[test]
fn an_old_git_is_named_before_a_press_and_after_it() -> TestResult {
    let Some(dir) = on_an_old_git("settle::an_old_git_is_named_before_a_press_and_after_it")?
    else {
        return Ok(());
    };
    std::fs::write(dir.join("old"), "")?;
    refused_for_age(&Repo::new()?, "2.34")
}

/// Dies with git's own usage text shown, or an answer lost, where the git under a merge being
/// settled is an old one by the time the chat has a new commit.
#[test]
fn a_git_that_is_old_by_the_finish_is_named_and_the_answers_stay() -> TestResult {
    let repo = Repo::new()?;
    if std::env::var_os("OLD_GIT_TEST").is_none() && !brings(&repo)? {
        return Ok(());
    }
    let name = "settle::a_git_that_is_old_by_the_finish_is_named_and_the_answers_stay";
    let Some(dir) = on_an_old_git(name)? else {
        return Ok(());
    };
    repo.bring(BringAsk::Start)?;
    repo.all(FILE, &Side::Theirs)?;
    std::fs::write(repo.lane.join("new.txt"), "new\n")?;
    repo.commit(&repo.lane, "The chat goes on")?;
    std::fs::write(dir.join("old"), "")?;
    for ask in [BringAsk::Start, BringAsk::Finish] {
        assert_eq!(repo.bring(ask).err(), Some(too_old("2.34")));
    }
    std::fs::remove_file(dir.join("old"))?;
    repo.bring(BringAsk::Start)?;
    let done = repo.bring(BringAsk::Finish)?;
    let said = done.said.unwrap_or_default();
    assert_eq!(said, "main is in this chat now, 1 file settled.");
    Ok(())
}

/// Dies with a merge into the project that leaves markers or a half-made merge there, or with
/// one that clashes offered as if it would go through.
#[test]
fn a_merge_that_would_clash_never_touches_the_project_folder() -> TestResult {
    let repo = Repo::new()?;
    let before = repo.seen(&repo.project)?;
    // An old git finds out by merging, and puts it back.
    let old = !brings(&repo)?;
    for ask in ["look", "merge"].into_iter().skip(usize::from(old)) {
        let merged = merge(&repo, ask);
        assert_eq!(merged.clashes, [FILE], "{ask}");
        let why = merged.refused.ok_or("not refused")?;
        assert!(why.contains("nothing was merged"), "{why}");
        assert_eq!(why.contains("Update git there"), old, "{why}");
        assert_eq!(repo.seen(&repo.project)?, before, "{ask}");
    }
    Ok(())
}

/// Dies with main brought in any other way than settled: the session's copy touched before the
/// end, main's other work left out, a commit without both parents, or drafts left behind.
#[test]
fn main_is_brought_into_the_sessions_copy_once_settled() -> TestResult {
    let repo = Repo::new()?;
    if !brings(&repo)? {
        return Ok(());
    }
    let (project, lane) = (repo.seen(&repo.project)?, repo.seen(&repo.lane)?);
    let offered = repo.bring(BringAsk::Look)?;
    assert_eq!((offered.active, offered.refused), (false, None));
    let begun = repo.bring(BringAsk::Start)?;
    let files: Vec<_> = begun
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.left))
        .collect();
    assert_eq!(files, [(FILE, 2)]);
    let early = repo.bring(BringAsk::Finish)?;
    assert!(
        early.active
            && early
                .said
                .is_some_and(|said| said.starts_with("1 file still"))
    );
    repo.all(FILE, &Side::Both)?;
    assert_eq!(
        repo.seen(&repo.lane)?,
        lane,
        "nothing is written before the end"
    );
    let done = repo.bring(BringAsk::Finish)?;
    assert_eq!(
        done.said.as_deref(),
        Some("main is in this chat now, 1 file settled.")
    );
    let text = std::fs::read_to_string(repo.lane.join(FILE))?;
    assert!(text.contains("= 30;\nconst LIMIT: u32 = 25;"), "{text}");
    assert_eq!(
        std::fs::read_to_string(repo.lane.join("calm.txt"))?,
        "calmer\n"
    );
    assert_eq!(git(&repo.lane, &["status", "--porcelain"])?.trim(), "");
    let main = git(&repo.project, &["rev-parse", "main"])?;
    let parents = git(&repo.lane, &["log", "-1", "--format=%P"])?;
    assert_eq!(
        parents.trim(),
        format!("{} {}", lane[0].trim(), main.trim())
    );
    assert_eq!(repo.seen(&repo.project)?, project);
    assert_eq!(std::fs::read_dir(drafts_dir(&repo.home))?.count(), 0);
    let merged = merge(&repo, "merge");
    assert!(
        merged
            .said
            .is_some_and(|said| said.starts_with("Merged yi/0f3e"))
    );
    Ok(())
}

/// Dies with an abandoned merge that leaves anything behind in the session's copy or the drafts.
#[test]
fn an_abandoned_merge_leaves_the_sessions_copy_as_it_was() -> TestResult {
    let repo = Repo::whole()?;
    if !brings(&repo)? {
        return Ok(());
    }
    std::fs::write(repo.lane.join("new.txt"), "not git's yet\n")?;
    let before = repo.seen(&repo.lane)?;
    repo.bring(BringAsk::Start)?;
    repo.all(FILE, &Side::Theirs)?;
    repo.settle("logo.bin", pick(WHOLE, Side::Theirs, None))?;
    let stopped = repo.bring(BringAsk::Abandon)?;
    assert!(!stopped.active);
    assert_eq!(repo.seen(&repo.lane)?, before);
    assert_eq!(std::fs::read_dir(drafts_dir(&repo.home))?.count(), 0);
    assert!(!answer(&repo.home, &repo.lane, FILE, DraftAsk::Open)?.dirty);
    Ok(())
}

/// Dies with a binary file merged by its lines, or a file main removed that cannot be removed or
/// kept, each as the person chose.
#[test]
fn a_binary_and_a_removed_file_are_brought_in_whole() -> TestResult {
    let repo = Repo::whole()?;
    if !brings(&repo)? {
        return Ok(());
    }
    let begun = repo.bring(BringAsk::Start)?;
    let files: Vec<_> = begun.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(files, ["gone.txt", "logo.bin", FILE]);
    let logo = repo.settle("logo.bin", SettleAsk::Start { again: false })?;
    let logo = logo.whole.ok_or("not a whole choice")?;
    assert_eq!((logo.yours.bytes, logo.theirs.bytes), (Some(5), Some(6)));
    let gone = repo.settle("gone.txt", SettleAsk::Start { again: false })?;
    let gone = gone.whole.ok_or("not a whole choice")?;
    assert_eq!(
        (gone.yours.text.as_deref(), gone.theirs.bytes),
        (Some("two\n"), None)
    );
    assert!(
        repo.settle("logo.bin", pick(WHOLE, Side::Both, None))?
            .stale
    );
    repo.settle("logo.bin", pick(WHOLE, Side::Theirs, None))?;
    repo.settle("gone.txt", pick(WHOLE, Side::Theirs, None))?;
    repo.all(FILE, &Side::Yours)?;
    repo.bring(BringAsk::Finish)?;
    assert_eq!(std::fs::read(repo.lane.join("logo.bin"))?.len(), 6);
    assert!(!repo.lane.join("gone.txt").exists());
    assert_eq!(git(&repo.lane, &["status", "--porcelain"])?.trim(), "");
    Ok(())
}

/// Dies with a commit made in the session's copy while its merge is settled left out of the merge,
/// or the answers already given lost to it.
#[test]
fn a_commit_made_meanwhile_is_merged_too() -> TestResult {
    let repo = Repo::new()?;
    if !brings(&repo)? {
        return Ok(());
    }
    repo.bring(BringAsk::Start)?;
    repo.all(FILE, &Side::Theirs)?;
    std::fs::write(
        repo.lane.join(FILE),
        mine().replace("60;\n\n", "60;\n// 語\n"),
    )?;
    repo.commit(&repo.lane, "the agent goes on")?;
    let moved = repo.bring(BringAsk::Finish)?;
    assert!(moved.active, "looked at once more before it is committed");
    assert_eq!(
        moved.files.iter().map(|f| f.left).sum::<usize>(),
        0,
        "{:?}",
        moved.files
    );
    let done = repo.bring(BringAsk::Finish)?;
    assert!(!done.active, "{done:?}");
    let want = theirs().replace("60;\n\n", "60;\n// 語\n");
    assert_eq!(std::fs::read_to_string(repo.lane.join(FILE))?, want);
    Ok(())
}

/// Dies with a merge's text written to the folder by a save, or thrown away by an older app's
/// bar, before the merge is finished.
#[test]
fn a_merges_text_is_only_written_by_finishing_it() -> TestResult {
    let repo = Repo::new()?;
    if !brings(&repo)? {
        return Ok(());
    }
    repo.bring(BringAsk::Start)?;
    repo.all(FILE, &Side::Theirs)?;
    let ask = |ask| answer(&repo.home, &repo.lane, FILE, ask);
    let held = ask(DraftAsk::Open)?;
    assert_eq!(held.merging.as_deref(), Some("main"));
    assert_eq!(ask(DraftAsk::Peek)?, held);
    let saved = ask(DraftAsk::Save {
        hash: held.hash.clone(),
    })?;
    assert!(saved.dirty && saved.base != saved.disk);
    assert_eq!(std::fs::read_to_string(repo.lane.join(FILE))?, mine());
    for refused in [
        ask(DraftAsk::Drop { hash: held.hash }),
        ask(DraftAsk::Keep { disk: held.disk }),
    ] {
        let why = refused.err().ok_or("not refused")?;
        assert!(why.contains("part of bringing main in"), "{why}");
    }
    Ok(())
}

/// Dies with main brought over work it could lose, or a person left without a reason why not.
#[test]
fn what_cannot_be_brought_in_is_said() -> TestResult {
    let repo = Repo::new()?;
    let trunk = bring(&repo.home, &repo.project, BringAsk::Start)?;
    assert!(trunk.project && trunk.refused.is_some_and(|why| why.contains("main itself")));

    let part = bring(&repo.home, &repo.lane.join("src"), BringAsk::Start)?;
    assert!(
        part.refused
            .is_some_and(|why| why.contains("works in src/, a part of the project"))
    );

    std::fs::write(repo.lane.join("calm.txt"), "being written\n")?;
    let pending = repo.bring(BringAsk::Start)?;
    assert!(pending.uncommitted && pending.refused.is_some());
    std::fs::write(repo.lane.join("calm.txt"), "calm\n")?;

    if !brings(&repo)? {
        return Ok(());
    }
    type_into(&repo.home, &repo.lane, FILE, "words of mine\n")?;
    let unsaved = repo.bring(BringAsk::Start)?;
    assert!(
        unsaved
            .refused
            .is_some_and(|why| why.contains("unsaved words in src/rate_limit.rs"))
    );
    let kept = answer(&repo.home, &repo.lane, FILE, DraftAsk::Open)?;
    assert_eq!(kept.text.as_deref(), Some("words of mine\n"));
    answer(
        &repo.home,
        &repo.lane,
        FILE,
        DraftAsk::Drop { hash: kept.hash },
    )?;

    repo.bring(BringAsk::Start)?;
    repo.all(FILE, &Side::Yours)?;
    repo.bring(BringAsk::Finish)?;
    let again = repo.bring(BringAsk::Start)?;
    assert!(
        again
            .refused
            .is_some_and(|why| why.contains("already has everything in main"))
    );
    // Merged into main, which has a commit more then, and the same files; until it has others.
    let branch = again.into;
    git(
        &repo.project,
        &["merge", "-q", "--no-ff", "-m", "Merge é", &branch],
    )?;
    let merged = repo.bring(BringAsk::Look)?;
    assert!(merged.refused.is_some(), "offered though nothing differs");
    std::fs::write(repo.project.join("new é.txt"), "new\n")?;
    git(&repo.project, &["add", "."])?;
    git(&repo.project, &["commit", "-qm", "Add a file"])?;
    let moved = repo.bring(BringAsk::Look)?;
    assert_eq!(moved.refused, None);
    Ok(())
}

/// Dies with a merge that does not clash made without being asked for.
#[test]
fn a_clean_merge_is_offered_first() -> TestResult {
    let repo = Repo::new()?;
    if !brings(&repo)? {
        return Ok(());
    }
    git(&repo.lane, &["reset", "-q", "--hard", "HEAD~1"])?;
    std::fs::write(repo.lane.join("mine.txt"), "mine\n")?;
    repo.commit(&repo.lane, "work beside")?;
    let before = repo.seen(&repo.lane)?;
    let begun = repo.bring(BringAsk::Start)?;
    assert!(begun.active && begun.files.is_empty(), "{begun:?}");
    assert_eq!(repo.seen(&repo.lane)?, before);
    let done = repo.bring(BringAsk::Finish)?;
    assert_eq!(done.said.as_deref(), Some("main is in this chat now."));
    assert_eq!(std::fs::read_to_string(repo.lane.join(FILE))?, theirs());
    Ok(())
}

/// Dies with a session given a copy another left while settling, shown that one's merge.
#[test]
fn a_merge_belongs_to_the_branch_it_was_begun_on() -> TestResult {
    let repo = Repo::new()?;
    if !brings(&repo)? {
        return Ok(());
    }
    repo.bring(BringAsk::Start)?;
    git(&repo.lane, &["switch", "-q", "-c", "yi/next"])?;
    let next = repo.bring(BringAsk::Look)?;
    assert_eq!((next.active, next.into.as_str()), (false, "yi/next"));
    assert!(!answer(&repo.home, &repo.lane, FILE, DraftAsk::Open)?.dirty);
    Ok(())
}
/// Dies with git's answer cut at its cap and read as if whole: the lines past the cut would be
/// merged as unchanged.
#[test]
fn a_comparison_too_long_to_read_is_refused() -> TestResult {
    let desk = Desk::unknown(&"\n".repeat(MAX_DRAFT), &"x\n".repeat(MAX_DRAFT / 2))?;
    let why = desk.start().err().ok_or("a cut answer was read")?;
    assert!(why.contains("output cut at"), "{why}");
    assert!(desk.ask(DraftAsk::Open)?.dirty, "the words typed are kept");
    Ok(())
}
