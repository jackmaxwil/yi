use crate::scratch::Scratch;
use crate::upstream::git;

use std::error::Error;
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use yi_runtime::ext::{Event, ExtOptions, Host, install};
use yi_runtime::harness::{
    Harness, JudgeFn, Wired, descendant_files, discover_gate, instruction_files, reminder, silent,
};
use yi_runtime::{AskOutcome, Asker, PermissionBroker, PermissionMode};
use yi_types::message::{AgentMessage, UserContent};

type TestResult = Result<(), Box<dyn Error>>;

fn repo(dir: &Path) -> Result<(), Box<dyn Error>> {
    git(dir, &["init", "-q"])
}

fn commit(dir: &Path) -> Result<(), Box<dyn Error>> {
    git(dir, &["add", "-A"])?;
    git(dir, &["commit", "-q", "-m", "fixture"])
}

fn options(cwd: &Path, home: &Path) -> ExtOptions {
    ExtOptions {
        cwd: cwd.to_path_buf(),
        home: home.to_path_buf(),
        mode: yi_runtime::PermissionMode::Yolo,
        user_system: String::new(),
        schema_instruction: None,
        context_window: 64_000,
        global_skills: Vec::new(),
        pointer: None,
        source: None,
        can_delegate: false,
    }
}

fn started(cwd: &Path, home: &Path) -> Host {
    let mut host = install(options(cwd, home));
    host.start(None, false);
    host
}

#[test]
fn nested_instruction() -> TestResult {
    let dir = Scratch::new("yi-harness-nested")?;
    let (home, project) = (dir.join("home"), dir.join("project"));
    std::fs::create_dir_all(&home)?;
    std::fs::create_dir_all(project.join("pkg"))?;
    repo(&project)?;
    std::fs::write(
        project.join("AGENTS.md"),
        "Root rule: keep the tree tidy.\n",
    )?;
    std::fs::write(
        project.join("pkg/AGENTS.md"),
        "NESTED_MARKER_PKG: never edit pkg/secret.env\n",
    )?;
    std::fs::write(project.join("pkg/a.rs"), "fn a() {}\n")?;
    commit(&project)?;
    let start = instruction_files(&project);
    assert!(
        start.iter().all(|path| !path.ends_with("pkg/AGENTS.md")),
        "nested file stays unloaded until touch: {start:?}"
    );
    let touched = descendant_files(&project, &project.join("pkg/a.rs"));
    assert!(
        touched.iter().any(|path| path.ends_with("pkg/AGENTS.md")),
        "{touched:?}"
    );
    let mut host = started(&project, &home);
    let assembled = host.system_prompt();
    assert!(assembled.contains("keep the tree tidy"), "{assembled}");
    assert!(
        !assembled.contains("NESTED_MARKER_PKG"),
        "nested file is not in the start prompt: {assembled}"
    );
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let into = std::sync::Arc::clone(&seen);
    host.set_deliver(std::sync::Arc::new(move |message| {
        if let AgentMessage::Custom {
            custom_type,
            content: UserContent::Text(text),
            ..
        } = message
            && custom_type == "reminder"
            && let Ok(mut all) = into.lock()
        {
            all.push(text);
        }
    }));
    host.dispatch(
        &Event::ToolCall {
            name: "read".to_owned(),
            target: Some(project.join("pkg/a.rs")),
        },
        None,
    );
    let notes = seen.lock().map(|all| all.join("\n")).unwrap_or_default();
    assert!(notes.contains("NESTED_MARKER_PKG"), "{notes}");
    Ok(())
}

#[test]
fn action_reminder() -> TestResult {
    let dir = Scratch::new("yi-harness-remind")?;
    let project = dir.join("project");
    std::fs::create_dir_all(project.join("pkg"))?;
    repo(&project)?;
    std::fs::write(project.join("AGENTS.md"), "Root rule.\n")?;
    std::fs::write(
        project.join("pkg/AGENTS.md"),
        "Package rule: keep pkg small.\n",
    )?;
    std::fs::write(project.join("pkg/a.rs"), "fn a() {}\n")?;
    commit(&project)?;
    let text = reminder(&project, Some(&project.join("pkg/a.rs")));
    assert!(text.contains("pkg/AGENTS.md"), "{text}");
    assert!(text.contains("keep pkg small"), "{text}");
    Ok(())
}

#[test]
fn discovered_gate() -> TestResult {
    let dir = Scratch::new("yi-harness-gate")?;
    let project = dir.join("project");
    std::fs::create_dir_all(&project)?;
    repo(&project)?;
    std::fs::write(project.join("justfile"), "check:\n    @true\n")?;
    commit(&project)?;
    assert_eq!(discover_gate(&project).as_deref(), Some("just check"));
    std::fs::write(
        project.join("AGENTS.md"),
        "Run `make test` before finishing.\n",
    )?;
    commit(&project)?;
    assert_eq!(discover_gate(&project).as_deref(), Some("make test"));
    Ok(())
}

#[test]
fn silent_repo_core() -> TestResult {
    let dir = Scratch::new("yi-harness-silent")?;
    let (home, project) = (dir.join("home"), dir.join("project"));
    std::fs::create_dir_all(&home)?;
    std::fs::create_dir_all(&project)?;
    repo(&project)?;
    std::fs::write(project.join("lib.rs"), "// existing comment\nfn lib() {}\n")?;
    commit(&project)?;
    assert!(silent(&project));
    assert!(discover_gate(&project).is_none());
    let mut host = install(options(&project, &home));
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let into = std::sync::Arc::clone(&seen);
    host.set_deliver(std::sync::Arc::new(move |message| {
        if let AgentMessage::Custom {
            custom_type,
            content: UserContent::Text(text),
            ..
        } = message
            && custom_type == "reminder"
            && let Ok(mut all) = into.lock()
        {
            all.push(text);
        }
    }));
    host.start(None, false);
    let notes = seen.lock().map(|all| all.join("\n")).unwrap_or_default();
    assert!(
        notes.is_empty(),
        "a silent repo writes no session reminder: {notes}"
    );
    let assembled = host.system_prompt();
    assert!(assembled.contains("Write no code comments"), "{assembled}");
    assert!(
        !assembled.contains("just check"),
        "silent repo must not invent a check: {assembled}"
    );
    let doctrine = yi_runtime::doctrine_fragment();
    assert!(doctrine.contains("existing code already uses comments"));
    assert!(doctrine.contains("portable core"));
    Ok(())
}

type Seen = Arc<Mutex<Vec<String>>>;

/// One harness over a committed project: a scripted model, and a person who answers every question
/// with `answer`, or nobody.
struct Rig {
    dir: Scratch,
    harness: Harness,
    asked: Seen,
    prompts: Seen,
}

fn said(seen: &Seen) -> Vec<String> {
    seen.lock().map(|all| all.clone()).unwrap_or_default()
}

fn note(seen: &Seen, text: &str) {
    if let Ok(mut all) = seen.lock() {
        all.push(text.to_owned());
    }
}

impl Rig {
    fn new(
        name: &str,
        files: &[(&str, &str)],
        answer: Option<AskOutcome>,
        reply: impl Fn(&str) -> Result<String, String> + Send + Sync + 'static,
    ) -> Result<Self, Box<dyn Error>> {
        let dir = Scratch::new(name)?;
        let project = dir.join("project");
        std::fs::create_dir_all(&project)?;
        repo(&project)?;
        for (path, text) in files {
            let path = project.join(path);
            path.parent().map(std::fs::create_dir_all).transpose()?;
            std::fs::write(path, text)?;
        }
        commit(&project)?;
        let (asked, prompts) = (Seen::default(), Seen::default());
        let into = Arc::clone(&asked);
        let asker = answer.map(|answer| -> Asker {
            Arc::new(move |ask: &yi_runtime::PermissionAsk<'_>| {
                note(&into, &format!("{}: {}", ask.title, ask.description));
                answer
            })
        });
        let (events, _receiver) = tokio::sync::broadcast::channel(64);
        // Yolo, where nothing else asks: a rule is the user's to waive in every mode.
        let mode = PermissionMode::Yolo;
        let broker = PermissionBroker::new(mode, project.clone(), Vec::new(), asker, events);
        let into = Arc::clone(&prompts);
        let judge: JudgeFn = Arc::new(move |prompt: &str| {
            note(&into, prompt);
            reply(prompt)
        });
        let harness = Harness::new(&project);
        harness.wire(Wired {
            home: dir.join("home"),
            broker: Some(Arc::new(broker)),
            wall: yi_runtime::Wall::default(),
            judge,
            store: Arc::new(|| None),
        });
        Ok(Self {
            dir,
            harness,
            asked,
            prompts,
        })
    }

    fn project(&self) -> std::path::PathBuf {
        self.dir.join("project")
    }

    fn write(&self, path: &str, text: &str) -> TestResult {
        Ok(std::fs::write(self.project().join(path), text)?)
    }

    /// A run opens on the project as it stands now.
    fn start(&self) -> TestResult {
        let store = yi_tools::Checkpoints::open(
            &yi_runtime::checkpoint::checkpoint_root(&self.dir.join("home")),
            &self.project(),
        )?;
        let tree = store.capture()?;
        self.harness.started(Some(tree.as_str().to_owned()));
        Ok(())
    }

    fn finish(&self) -> Option<String> {
        self.harness
            .finish(&(Arc::new(|| false) as yi_tools::CancelFlag))
    }

    fn call(&self, tool: &str, args: Value) -> Option<String> {
        let args = args.as_object().cloned().unwrap_or_default();
        self.harness.deny(&self.project(), tool, &args, true)
    }
}

fn reads(prompt: &str) -> bool {
    prompt.contains("a repository's own instructions to coding agents")
}

/// A model with nothing to report.
fn quiet(_prompt: &str) -> Result<String, String> {
    Ok("[]".to_owned())
}

const COUNTED: &str = "echo ran >> ../runs; test ! -f broken";

fn runs(rig: &Rig) -> usize {
    std::fs::read_to_string(rig.dir.join("runs")).map_or(0, |text| text.lines().count())
}

/// Dies with the check taken on the model's word, or on a pass older than the last change: a shell
/// command is a change like any other, and an unchanged tree is not checked twice.
#[test]
fn yi_runs_the_check_itself_on_the_tree_as_it_is() -> TestResult {
    let rig = Rig::new("yi-h-check", &[("a.rs", "a\n")], None, quiet)?;
    rig.harness.set_gate(COUNTED.to_owned(), None);
    rig.start()?;
    assert_eq!(
        rig.finish(),
        None,
        "a run that changed nothing owes nothing"
    );
    assert_eq!(runs(&rig), 0);
    rig.start()?;
    rig.write("broken", "x")?;
    let refused = rig.finish().ok_or("a red check must hold the finish")?;
    assert!(
        refused.contains(COUNTED) && refused.contains("did not pass"),
        "{refused}"
    );
    std::fs::remove_file(rig.project().join("broken"))?;
    rig.write("a.rs", "b\n")?;
    assert_eq!(rig.finish(), None, "green on this tree");
    assert_eq!(runs(&rig), 2);
    rig.start()?;
    assert_eq!(rig.finish(), None);
    assert_eq!(runs(&rig), 2, "nothing changed since the pass");
    Ok(())
}

/// Dies with the check run twice on one tree, or with a run of something like it taken for it.
#[test]
fn the_models_own_run_of_the_check_counts_for_that_tree_alone() -> TestResult {
    let rig = Rig::new("yi-h-own-run", &[("a.rs", "a\n")], None, quiet)?;
    rig.harness.set_gate(COUNTED.to_owned(), None);
    for (command, change_after, expected) in [
        (COUNTED.to_owned(), false, 0),
        (COUNTED.to_owned(), true, 1),
        (format!("{COUNTED} | tail -1"), false, 2),
        (format!("echo {COUNTED}"), false, 3),
    ] {
        rig.start()?;
        rig.write("a.rs", &format!("{expected}\n"))?;
        rig.harness.passed(&command);
        if change_after {
            rig.write("a.rs", "changed since\n")?;
        }
        assert_eq!(rig.finish(), None, "{command}");
        assert_eq!(runs(&rig), expected, "{command}");
    }
    Ok(())
}

/// Dies with a red check waived in silence, or asked about before three tries: No sends the work
/// back, Yes ends it, and with nobody there the last word is a report of what is open.
#[test]
fn a_check_still_red_after_three_tries_is_the_users_to_waive() -> TestResult {
    for answer in [Some(AskOutcome::AllowOnce), Some(AskOutcome::Reject), None] {
        let rig = Rig::new("yi-h-stuck", &[("a.rs", "a\n")], answer, quiet)?;
        rig.harness.set_gate("false".to_owned(), None);
        rig.start()?;
        rig.write("a.rs", "b\n")?;
        for _ in 0..3 {
            let refused = rig.finish().ok_or("refused")?;
            assert!(refused.contains("Not finished"), "{refused}");
        }
        assert!(said(&rig.asked).is_empty(), "three tries come first");
        let fourth = rig.finish();
        match answer {
            Some(AskOutcome::AllowOnce) => assert_eq!(fourth, None),
            Some(_) => {
                let sent = fourth.ok_or("no sends it back")?;
                assert!(sent.contains("not waived"), "{sent}");
                let again = rig.finish().ok_or("the count starts over")?;
                assert!(again.contains("Not finished"), "{again}");
            }
            None => {
                let last = fourth.ok_or("one last word")?;
                assert!(last.contains("the work is not done"), "{last}");
                assert_eq!(rig.finish(), None, "and then it may end");
            }
        }
        assert_eq!(said(&rig.asked).len(), usize::from(answer.is_some()));
    }
    Ok(())
}

/// Dies with the question to the user cut without saying so.
#[test]
fn a_long_failure_is_cut_loudly_in_the_question() -> TestResult {
    let files = [("a.rs", "a\n")];
    let rig = Rig::new("yi-h-long", &files, Some(AskOutcome::AllowOnce), quiet)?;
    let loud = "for n in $(seq 60); do echo a failing line of the project number $n; done; false";
    rig.harness.set_gate(loud.to_owned(), None);
    rig.start()?;
    rig.write("a.rs", "b\n")?;
    for _ in 0..4 {
        rig.finish();
    }
    let asked = said(&rig.asked).join("\n");
    assert!(asked.contains("ASK_CHARS"), "{asked}");
    Ok(())
}

/// This repository's own instruction file: a real one, at its real size.
const RULES: &str = include_str!("../../../AGENTS.md");

/// Dies with a rule in another language, or one spelled without "never", read as no rule at all;
/// or with a value the model made up taken for one the file states.
#[test]
fn a_model_reads_the_rules_and_only_the_files_own_words_count() -> TestResult {
    let files = [
        (
            "AGENTS.md",
            "# 規則\n\n- `schema.lock` は\n  変更しない。\n- 親切に。\n",
        ),
        ("schema.lock", "1\n"),
    ];
    let rig = Rig::new("yi-h-read", &files, None, |prompt| {
        assert!(prompt.contains("3: - `schema.lock` は"), "{prompt}");
        Ok(r#"[{"line": 3, "kind": "path", "value": "schema.lock"},
               {"line": 5, "kind": "path", "value": "ok.txt"}]"#
            .to_owned())
    })?;
    let denied = rig
        .call("write", json!({"path": "schema.lock", "content": "2"}))
        .ok_or("a closed path is refused")?;
    assert!(
        denied.contains("AGENTS.md:3: - `schema.lock` は 変更しない。"),
        "{denied}"
    );
    assert_eq!(
        rig.call("write", json!({"path": "ok.txt", "content": "2"})),
        None,
        "line 5 never says ok.txt"
    );
    let again = Rig::new("yi-h-read-2", &files, None, |_| {
        Err("the reading is on disk".to_owned())
    })?;
    std::fs::create_dir_all(again.dir.join("home/.yi"))?;
    std::fs::rename(
        rig.dir.join("home/.yi/repo-rules"),
        again.dir.join("home/.yi/repo-rules"),
    )?;
    assert!(
        again
            .call("write", json!({"path": "schema.lock", "content": "2"}))
            .is_some()
    );
    assert!(
        said(&again.prompts).is_empty(),
        "an unchanged file is read once"
    );
    Ok(())
}

/// Dies with an uncommitted edit adding or lifting a rule: committing is the user's approval.
#[test]
fn only_the_committed_text_is_the_rule() -> TestResult {
    let files = [
        ("AGENTS.md", "Do not edit `kept.txt`.\n"),
        ("kept.txt", "1\n"),
    ];
    let rig = Rig::new("yi-h-commit", &files, None, |_| Err("offline".to_owned()))?;
    rig.write("AGENTS.md", "Do not edit `other.txt`.\n")?;
    assert!(
        rig.call("write", json!({"path": "kept.txt", "content": "2"}))
            .is_some()
    );
    assert_eq!(
        rig.call("write", json!({"path": "other.txt", "content": "2"})),
        None
    );
    commit(&rig.project())?;
    assert_eq!(
        rig.call("write", json!({"path": "kept.txt", "content": "2"})),
        None
    );
    assert!(
        rig.call("write", json!({"path": "other.txt", "content": "2"}))
            .is_some()
    );
    Ok(())
}

/// Dies with a rule waived by a question about something else, or asked of nobody: the first call is
/// refused with the line, the same call again asks the user, and a yes covers that file alone.
#[test]
fn a_closed_path_is_refused_then_asked_about() -> TestResult {
    let text = "Never edit `a.lock` or anything like it.\nNever edit `b.lock`.\n";
    let files = [("AGENTS.md", text), ("a.lock", "1\n"), ("b.lock", "1\n")];
    for answer in [Some(AskOutcome::AllowOnce), Some(AskOutcome::Reject), None] {
        let rig = Rig::new("yi-h-ask", &files, answer, |_| Err("offline".to_owned()))?;
        let edit = || rig.call("write", json!({"path": "a.lock", "content": "2"}));
        let first = edit().ok_or("refused first")?;
        assert!(first.contains("make the same call again"), "{first}");
        assert!(said(&rig.asked).is_empty());
        let second = edit();
        assert_eq!(
            second.is_none(),
            answer == Some(AskOutcome::AllowOnce),
            "{second:?}"
        );
        if answer.is_none() {
            assert!(second.is_some_and(|text| text.contains("say so in the report")));
        }
        assert!(
            rig.call("write", json!({"path": "b.lock", "content": "2"}))
                .is_some()
        );
    }
    Ok(())
}

/// Dies with the rules themselves open to an agent's edit on anything but the user's own yes.
#[test]
fn the_rule_file_changes_only_on_the_users_yes() -> TestResult {
    for (answer, open) in [
        (Some(AskOutcome::AllowOnce), true),
        (Some(AskOutcome::Reject), false),
        (None, false),
    ] {
        let rig = Rig::new("yi-h-own", &[("AGENTS.md", "Be kind.\n")], answer, quiet)?;
        let denied = rig.call("write", json!({"path": "AGENTS.md", "content": "x"}));
        assert_eq!(denied.is_none(), open, "{denied:?}");
    }
    Ok(())
}

/// Dies with a rule on commands beaten by a spelling, with a script judged by its name alone, or
/// with a harmless command refused because it mentions the forbidden words.
#[test]
fn a_command_is_judged_by_what_it_does() -> TestResult {
    let token = format!("ghp_{}", "a".repeat(36));
    let ship = format!("TOKEN={token}\ngit push -f\n");
    let files = [
        ("AGENTS.md", "- Never run `git push --force`.\n"),
        ("ship.sh", ship.as_str()),
    ];
    let rig = Rig::new("yi-h-command", &files, None, |prompt| {
        if reads(prompt) {
            return Ok(
                r#"[{"line": 1, "kind": "command", "value": "git push --force"}]"#.to_owned(),
            );
        }
        let breaks = prompt.contains("push -f") || prompt.contains("+main");
        let quote = r#"[{"rule": 1, "quote": "Never run `git push --force`"}]"#;
        let made_up = r#"[{"rule": 1, "quote": "never echo"}]"#;
        Ok(if breaks { quote } else { made_up }.to_owned())
    })?;
    for command in ["git push origin +main", "bash ship.sh"] {
        let denied = rig
            .call("bash", json!({"command": command}))
            .ok_or(command)?;
        assert!(
            denied.contains("AGENTS.md:1") && denied.contains("--force"),
            "{denied}"
        );
    }
    let harmless = json!({"command": "echo never git push --force"});
    assert_eq!(
        rig.call("bash", harmless),
        None,
        "a quote the rule does not hold is no reason"
    );
    let prompts = said(&rig.prompts).join("\n");
    assert!(!prompts.contains(&token), "a secret left the machine");
    let code = json!({"code": "subprocess.run(['git', 'push', '-f'])  # push -f"});
    assert!(
        rig.call("ipython", code).is_some(),
        "Python runs commands too"
    );
    Ok(())
}

/// Dies with what a script holds cut from the judge's view in silence.
#[test]
fn a_command_that_runs_much_says_what_was_left_out() -> TestResult {
    let long = "echo a line of the script\n".repeat(600);
    let files = [
        ("AGENTS.md", "- Never run `x`.\n"),
        ("a.sh", long.as_str()),
        ("b.sh", "b\n"),
        ("c.sh", "c\n"),
        ("d.sh", "d\n"),
    ];
    let rig = Rig::new("yi-h-scripts", &files, None, |prompt| {
        Ok(if reads(prompt) {
            r#"[{"line": 1, "kind": "command", "value": "x"}]"#
        } else {
            "[]"
        }
        .to_owned())
    })?;
    assert_eq!(
        rig.call(
            "bash",
            json!({"command": "sh a.sh; sh b.sh; sh c.sh; sh d.sh"})
        ),
        None
    );
    let prompts = said(&rig.prompts).join("\n");
    assert!(
        prompts.contains("SCRIPT_CHARS") && prompts.contains("SCRIPTS"),
        "{prompts}"
    );
    Ok(())
}

/// Dies with a protected file changed through the shell going unseen, with no word of who changed
/// it, or with the user's No leaving it changed.
#[test]
fn a_protected_file_changed_by_any_hand_is_found_and_traced() -> TestResult {
    let files = [("AGENTS.md", "Never edit `a.lock`.\n"), ("a.lock", "1\n")];
    for answer in [Some(AskOutcome::AllowOnce), Some(AskOutcome::Reject), None] {
        let rig = Rig::new("yi-h-trace", &files, answer, |prompt| match reads(prompt) {
            true => Ok(r#"[{"line": 1, "kind": "path", "value": "a.lock"}]"#.to_owned()),
            false => Ok("[]".to_owned()),
        })?;
        rig.start()?;
        rig.write("a.lock", "2\n")?;
        commit(&rig.project())?;
        let refused = rig.finish();
        let asked = said(&rig.asked).join("\n");
        let now = std::fs::read_to_string(rig.project().join("a.lock"))?;
        match answer {
            Some(AskOutcome::AllowOnce) => {
                assert_eq!(refused, None);
                assert!(
                    asked.contains("changed by commit") && asked.contains("fixture"),
                    "{asked}"
                );
                let rule = "\nThe rule: AGENTS.md:1: Never edit `a.lock`.";
                assert!(
                    asked.contains(rule),
                    "a folder path hides the rule on the card: {asked}"
                );
                assert_eq!(now, "2\n");
            }
            Some(_) => {
                assert!(refused.is_some_and(|text| text.contains("a.lock")));
                assert_eq!(now, "1\n", "No puts it back");
            }
            None => assert!(
                refused.is_some_and(|text| text.contains("a.lock") && text.contains("report"))
            ),
        }
    }
    Ok(())
}

/// Dies with another chat's record read unasked, or with a change nobody recorded passed off as known.
#[test]
fn an_untraced_change_asks_before_it_looks_further() -> TestResult {
    let files = [("AGENTS.md", "Never edit `a.lock`.\n"), ("a.lock", "1\n")];
    let rig = Rig::new("yi-h-unknown", &files, Some(AskOutcome::Reject), |_| {
        Err("offline".to_owned())
    })?;
    rig.start()?;
    rig.write("a.lock", "2\n")?;
    rig.finish();
    let asked = said(&rig.asked);
    assert!(
        asked
            .first()
            .is_some_and(|text| text.starts_with("Look further")),
        "{asked:?}"
    );
    assert!(
        asked
            .get(1)
            .is_some_and(|text| text.contains("nothing recorded says why")),
        "{asked:?}"
    );
    Ok(())
}

/// Dies with files a pull brought in held against the work that pulled them.
#[test]
fn an_older_commit_pulled_in_is_not_this_works_change() -> TestResult {
    let files = [("AGENTS.md", "Never edit `a.lock`.\n"), ("a.lock", "1\n")];
    let rig = Rig::new("yi-h-pull", &files, None, |_| Err("offline".to_owned()))?;
    let project = rig.project();
    git(&project, &["checkout", "-q", "-b", "other"])?;
    rig.write("a.lock", "2\n")?;
    git(&project, &["add", "-A"])?;
    let who = ["-c", "user.name=t", "-c", "user.email=t@t"];
    let old = yi_tools::command("git")
        .current_dir(&project)
        .args(who)
        .args(["commit", "-q", "-m", "older"])
        .env("GIT_COMMITTER_DATE", "2020-01-01T00:00:00Z")
        .status()?;
    assert!(old.success());
    git(&project, &["checkout", "-q", "-"])?;
    rig.start()?;
    git(&project, &["merge", "-q", "--ff-only", "other"])?;
    assert_eq!(rig.finish(), None);
    Ok(())
}

/// Dies with a written rule about style, language or structure left to chance at the finish, or with
/// a finding that quotes no rule or no changed line sent to Yi as if the repository had said it.
#[test]
fn finished_changes_are_read_against_every_written_rule() -> TestResult {
    let (at, rule) = (RULES.lines().enumerate())
        .filter_map(|(at, line)| Some((at, line.strip_prefix("- ")?)))
        .last()
        .ok_or("this repository's own rules hold a list")?;
    let line = at.saturating_add(1);
    let files = [("AGENTS.md", RULES), ("a.rs", "fn a() {}\n")];
    let rig = Rig::new("yi-h-style", &files, None, move |prompt| {
        if reads(prompt) || !prompt.contains("+fn get_a") {
            return Ok("[]".to_owned());
        }
        let row = |quote: &str, code: &str| {
            json!({"file": "AGENTS.md", "line": line, "quote": quote,
            "path": "a.rs", "code": code, "why": "It is an accessor."})
        };
        Ok(json!([
            row(rule, "fn get_a() {}"),
            row("taste says", "fn get_a() {}"),
            row(rule, "fn not_there() {}")
        ])
        .to_string())
    })?;
    rig.harness.set_gate("true".to_owned(), None);
    rig.start()?;
    rig.write("a.rs", "fn get_a() {}\n")?;
    let refused = rig.finish().ok_or("a broken style rule holds the finish")?;
    assert_eq!(refused.matches("breaks AGENTS.md").count(), 1, "{refused}");
    let before = said(&rig.prompts).len();
    assert!(rig.finish().is_some(), "still broken");
    assert_eq!(
        said(&rig.prompts).len(),
        before,
        "the same changes are read once"
    );
    rig.write("a.rs", "fn b() {}\n")?;
    assert_eq!(rig.finish(), None);
    Ok(())
}

/// Dies with a cut of the changes, or of the findings, kept from the model that acts on them.
#[test]
fn changes_too_large_to_read_whole_are_named() -> TestResult {
    let files = [("AGENTS.md", "- Be kind.\n"), ("a.txt", "a\n")];
    let rig = Rig::new("yi-h-large", &files, None, |prompt| {
        if reads(prompt) || !prompt.contains("+unkind") {
            return Ok("[]".to_owned());
        }
        let row = json!({"file": "AGENTS.md", "line": 1, "quote": "Be kind", "path": "k.txt", "code": "unkind", "why": ""});
        Ok(Value::from(vec![row; 12]).to_string())
    })?;
    rig.harness.set_gate("true".to_owned(), None);
    rig.start()?;
    rig.write("big.txt", &"a line of a generated file\n".repeat(3_000))?;
    let told = rig.finish().ok_or("an unread part is said")?;
    assert!(
        told.contains("PIECE_CHARS") && told.contains("do not call the work done"),
        "{told}"
    );
    assert_eq!(rig.finish(), None, "said once");
    rig.start()?;
    for n in 0..9 {
        rig.write(
            &format!("part{n}.txt"),
            &"another line of text\n".repeat(2_600),
        )?;
    }
    let told = rig.finish().ok_or("the parts past the cap are said")?;
    assert!(told.contains("PIECES"), "{told}");
    rig.write("k.txt", "unkind\n")?;
    for n in 0..9 {
        std::fs::remove_file(rig.project().join(format!("part{n}.txt")))?;
    }
    let refused = rig.finish().ok_or("twelve findings")?;
    assert!(refused.contains("FINDINGS"), "{refused}");
    Ok(())
}

/// Dies with work called done over rules no model could read.
#[test]
fn rules_nobody_could_judge_are_reported() -> TestResult {
    let files = [("AGENTS.md", RULES), ("a.rs", "a\n")];
    let rig = Rig::new("yi-h-offline", &files, None, |_| Err("no key".to_owned()))?;
    rig.harness.set_gate("true".to_owned(), None);
    rig.start()?;
    rig.write("a.rs", "b\n")?;
    let told = rig.finish().ok_or("said before the end")?;
    assert!(
        told.contains("not judged") && told.contains("no key"),
        "{told}"
    );
    assert_eq!(rig.finish(), None);
    Ok(())
}

/// Dies with a rule file inside a package read for no change in it, when the root has none.
#[test]
fn a_nested_rule_file_alone_holds_the_finish() -> TestResult {
    let files = [
        ("pkg/AGENTS.md", "Never edit `a.lock`.\n"),
        ("pkg/a.lock", "1\n"),
    ];
    let rig = Rig::new("yi-h-nested", &files, None, |_| Err("offline".to_owned()))?;
    rig.start()?;
    rig.write("pkg/a.lock", "2\n")?;
    let refused = rig.finish().ok_or("the nested rule holds")?;
    assert!(refused.contains("pkg/AGENTS.md:1"), "{refused}");
    Ok(())
}

/// Dies with an unread rule forgotten because the check failed in the same round.
#[test]
fn an_unread_part_outlives_a_red_check() -> TestResult {
    let files = [("AGENTS.md", "- Be kind.\n")];
    let rig = Rig::new("yi-h-both", &files, None, quiet)?;
    rig.harness.set_gate("test -f ../fixed".to_owned(), None);
    rig.start()?;
    rig.write("big.txt", &"a line of a generated file\n".repeat(3_000))?;
    assert!(
        rig.finish()
            .is_some_and(|text| text.contains("did not pass"))
    );
    std::fs::write(rig.dir.join("fixed"), "")?;
    assert!(
        rig.finish()
            .is_some_and(|text| text.contains("PIECE_CHARS"))
    );
    Ok(())
}

/// Dies with a run the user stopped held open by a check, or its changes forgotten by the next one.
#[test]
fn a_stopped_finish_ends_and_leaves_its_work_owed() -> TestResult {
    let rig = Rig::new("yi-h-stop", &[("a.rs", "a\n")], None, quiet)?;
    rig.harness.set_gate("false".to_owned(), None);
    rig.start()?;
    rig.write("a.rs", "b\n")?;
    let stop: yi_tools::CancelFlag = Arc::new(|| true);
    assert_eq!(rig.harness.finish(&stop), None);
    rig.start()?;
    assert!(rig.finish().is_some(), "the next run still owes the check");
    Ok(())
}
