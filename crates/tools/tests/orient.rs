use std::error::Error;
use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{Map, Value, json};
use yi_tools::{
    GetContextTool, RoutedGetContextTool, SemanticNeighborhood, SemanticProvider, Tool, ToolContext,
};
use yi_types::message::Content;

use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

#[expect(
    clippy::disallowed_methods,
    reason = "the fixture repo is built by git itself; run_captured is the tool's path, not the test's"
)]
fn git(root: &Path, args: &[&str]) -> TestResult {
    let status = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    assert!(status.success(), "git {args:?} failed");
    Ok(())
}

/// A fixture repo with two commits, a gate manifest, and a mining store, so
/// every layer but ripwire's has something to report.
fn fixture(tag: &str) -> Result<Scratch, Box<dyn Error>> {
    let dir = Scratch::new(&format!("yi-orient-{tag}"))?;
    let root = &dir;
    fs::write(root.join("Cargo.toml"), "[package]\nname = \"fixture\"\n")?;
    fs::write(
        root.join("alpha.rs"),
        "pub fn alpha() {\n    let x = 1;\n}\n",
    )?;
    git(root, &["init", "--initial-branch=main"])?;
    git(root, &["config", "user.email", "fixture@example.com"])?;
    git(root, &["config", "user.name", "Fixture"])?;
    git(root, &["add", "Cargo.toml", "alpha.rs"])?;
    git(root, &["commit", "-m", "one"])?;
    fs::write(root.join("beta.rs"), "pub struct Beta;\n")?;
    fs::write(
        root.join("alpha.rs"),
        "pub fn alpha() {\n    let x = 2;\n}\n",
    )?;
    git(root, &["add", "beta.rs", "alpha.rs"])?;
    // Ten paths tied at one touch each: without a deterministic tie-break the
    // heat layer reorders between runs.
    for index in 0..10 {
        let name = format!("tie{index:02}.txt");
        fs::write(root.join(&name), "tie\n")?;
        git(root, &["add", &name])?;
    }
    git(root, &["commit", "-m", "two"])?;
    fs::create_dir_all(root.join(".yi/mining"))?;
    fs::write(
        root.join(".yi/mining/issues.jsonl"),
        "{\"fingerprint\":\"fp-1\",\"title\":\"stale baseline\"}\n",
    )?;
    Ok(dir)
}

fn run(root: &Path, input: Map<String, Value>) -> String {
    run_in(&ToolContext::new(root.to_path_buf()), input).0
}

fn run_in(context: &ToolContext, input: Map<String, Value>) -> (String, Option<Value>) {
    let output = GetContextTool.execute(input, context);
    let text = (output.result.content.iter())
        .map(|content| match content {
            Content::Text { text, .. } => text.clone(),
            _ => String::new(),
        })
        .collect();
    (text, output.value)
}

#[test]
fn packet_is_byte_stable_across_two_runs_on_one_tree() -> TestResult {
    let dir = fixture("stable")?;
    let first = run(&dir, Map::new());
    let second = run(&dir, Map::new());
    assert_eq!(
        first, second,
        "orientation packet must not drift between runs on a fixed tree"
    );
    assert!(
        first.contains("   2  alpha.rs"),
        "change heat must count the twice-touched file: {first}"
    );
    assert!(
        first.contains("cargo test  (Cargo.toml)"),
        "gate layer must name the detected manifest: {first}"
    );
    assert!(
        first.contains("fp-1  stale baseline"),
        "mining layer must carry the planted fingerprint: {first}"
    );
    Ok(())
}

/// Sections as (name, first body line). The header count is checked against
/// this, so the assertion holds whether or not the machine has ripwire.
fn sections(packet: &str) -> Vec<(String, String)> {
    packet
        .split("\n## ")
        .skip(1)
        .map(|section| {
            let (name, body) = section.split_once('\n').unwrap_or((section, ""));
            (
                name.to_owned(),
                body.lines().next().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

#[test]
fn every_layer_is_named_and_the_header_counts_only_the_layers_asked() -> TestResult {
    let dir = fixture("honest-header")?;
    let packet = run(&dir, Map::new());
    let sections = sections(&packet);
    assert_eq!(sections.len(), 6, "six named layers: {packet}");
    for (name, first) in &sections {
        assert!(
            !first.is_empty(),
            "layer {name} must say something, absence included: {packet}"
        );
    }
    let asked: Vec<&(String, String)> = sections
        .iter()
        .filter(|(_, first)| !first.starts_with("not asked: "))
        .collect();
    let present = asked
        .iter()
        .filter(|(_, first)| !first.starts_with("absent: "))
        .count();
    let header = packet.lines().nth(1).unwrap_or_default();
    let expected = if present == asked.len() {
        "COMPLETE".to_owned()
    } else {
        format!("PARTIAL - {present} of {} layers", asked.len())
    };
    assert_eq!(header, expected, "header must count the layers asked for");
    assert!(
        packet.contains("## symbol neighborhood\nnot asked: pass symbol="),
        "a layer with no argument is not asked, never absent: {packet}"
    );
    assert!(
        packet.contains("## task map\nnot asked: pass task="),
        "{packet}"
    );
    Ok(())
}

#[test]
fn a_repository_with_no_mining_store_does_not_count_the_issues_layer() -> TestResult {
    let dir = fixture("no-mining")?;
    fs::remove_dir_all(dir.join(".yi"))?;
    let packet = run(&dir, Map::new());
    let header = packet.lines().nth(1).unwrap_or_default();
    assert_eq!(header, "COMPLETE", "{packet}");
    assert!(
        packet.contains("## prior issues\nnot asked: no .yi/mining/issues.jsonl"),
        "{packet}"
    );
    Ok(())
}

#[test]
fn an_absent_asked_layer_makes_the_header_partial() -> TestResult {
    let dir = fixture("partial-header")?;
    fs::remove_file(dir.join("Cargo.toml"))?;
    let packet = run(&dir, Map::new());
    assert!(
        packet.contains("PARTIAL - 3 of 4 layers"),
        "the denominator is the layers asked for: {packet}"
    );
    assert!(
        packet.contains("## gate commands\nabsent: no gate manifest"),
        "{packet}"
    );
    Ok(())
}

#[test]
fn the_task_argument_adds_one_layer_to_the_denominator() -> TestResult {
    let dir = fixture("task-count")?;
    let mut input = Map::new();
    input.insert("task".to_owned(), json!("change what alpha returns"));
    let packet = run(&dir, input);
    let header = packet.lines().nth(1).unwrap_or_default();
    assert!(
        header == "COMPLETE" || header.starts_with("PARTIAL - 3 of 4 layers"),
        "a task map is asked for and counted: {packet}"
    );
    assert!(!packet.contains("## task map\nnot asked:"), "{packet}");
    Ok(())
}

#[test]
fn oversized_skeleton_layer_names_its_truncation() -> TestResult {
    let dir = fixture("clamped")?;
    for index in 0..60 {
        fs::write(
            dir.join(format!("gen{index:03}.rs")),
            "pub fn generated() {}\n",
        )?;
    }
    let packet = run(&dir, Map::new());
    assert!(
        packet.contains("[skeletons truncated: 40 of 62 files at the 40-file cap;"),
        "a clamped layer must name what it cut: {packet}"
    );
    Ok(())
}

/// The walk stopped at 2,000 source files with no word, and the footer's total read as the whole
/// tree. Dies with 2,001 files reported as "of 2000", or 2,000 files claiming a stop.
#[test]
fn the_skeleton_scan_names_where_it_stopped() -> TestResult {
    let footer = |extra: usize| -> Result<String, Box<dyn Error>> {
        let dir = fixture(&format!("scan-{extra}"))?;
        for index in 0..extra {
            fs::write(dir.join(format!("g{index:04}.rs")), "pub fn g() {}\n")?;
        }
        let packet = run(&dir, Map::new());
        let row = skeleton_layer(&packet)
            .lines()
            .find(|row| row.starts_with("[skeletons"));
        Ok(row.ok_or("no footer")?.to_owned())
    };
    let cap = "files at the 40-file cap;";
    assert!(footer(1_998)?.starts_with(&format!("[skeletons truncated: 40 of 2000 {cap} read")));
    let scan = "scan stopped at SKELETON_SCAN 2000; read";
    assert!(footer(1_999)?.starts_with(&format!("[skeletons truncated: 40 of 2000+ {cap} {scan}")));
    Ok(())
}

/// The 4 KB layer clamp cut the skeleton layer mid-entry and dropped its own footer, the one
/// row that says how to see the rest.
#[test]
fn a_byte_capped_skeleton_layer_ends_on_whole_rows_with_its_footer() -> TestResult {
    let dir = fixture("byte-capped")?;
    let body: String = (0..12)
        .map(|n| format!("pub fn a_rather_long_generated_function_name_{n:02}() {{}}\n"))
        .collect();
    for index in 0..30 {
        fs::write(dir.join(format!("wide{index:02}.rs")), &body)?;
    }
    let packet = run(&dir, Map::new());
    let layer = skeleton_layer(&packet);
    assert!(!layer.contains("layer cap 4000"), "{layer}");
    let last = layer.trim_end().lines().last().unwrap_or_default();
    assert!(
        last.starts_with("[skeletons truncated: ")
            && last.contains(" of 32 files at the 4000-byte layer budget;"),
        "{layer}"
    );
    assert!(layer.len() <= 4_000, "{}", layer.len());
    for row in layer
        .lines()
        .filter(|row| row.contains("generated_function_name"))
    {
        assert!(row.ends_with("() {}"), "a row cut mid-entry: {row:?}");
    }
    Ok(())
}

#[test]
fn symbol_argument_reaches_the_neighborhood_layer() -> TestResult {
    let dir = fixture("symbol")?;
    let mut input = Map::new();
    input.insert("symbol".to_owned(), json!("yi_tools.orient"));
    let packet = run(&dir, input);
    assert!(
        !packet.contains("## symbol neighborhood\nnot asked:"),
        "a named symbol must not report itself unasked: {packet}"
    );
    Ok(())
}

fn skeleton_layer(packet: &str) -> &str {
    packet
        .split("\n## ")
        .find_map(|section| section.strip_prefix("file skeletons\n"))
        .unwrap_or_default()
}

/// Forty-five files that sort ahead of the one that matters, so a name-ordered
/// walk spends the whole layer before reaching it.
fn crowded(tag: &str) -> Result<Scratch, Box<dyn Error>> {
    let dir = fixture(tag)?;
    for index in 0..45 {
        fs::write(
            dir.join(format!("gen{index:03}.rs")),
            "pub fn generated() {}\n",
        )?;
    }
    Ok(dir)
}

#[test]
fn skeletons_rank_the_file_defining_the_symbol_first() -> TestResult {
    let dir = crowded("symbol-rank")?;
    let heads: String = (0..12).map(|n| format!("pub fn f{n}() {{}}\n")).collect();
    fs::write(
        dir.join("zz_needle.rs"),
        format!("pub fn needle_target() -> u8 {{\n    7\n}}\n{heads}"),
    )?;
    let mut input = Map::new();
    input.insert("symbol".to_owned(), json!("needle_target"));
    let packet = run(&dir, input);
    let layer = skeleton_layer(&packet);
    assert!(
        layer.contains("zz_needle.rs\n  pub fn needle_target() -> u8"),
        "the only file defining the symbol must keep its skeleton: {layer}"
    );
    assert!(
        layer.contains(
            "  pub fn f10() {}\n  [12 of 13 heads, cap 12 per file — grep def=true for all]"
        ),
        "a file cut at its head cap must say so: {layer}"
    );
    assert!(
        layer.contains(
            "[order: 1 defining `needle_target`, 0 mentioning it, 2 with change heat, then name]"
        ),
        "the layer must say how it ordered the files: {layer}"
    );
    assert!(
        layer.contains("[skeletons truncated: 40 of 48 files at the 40-file cap;"),
        "the cut must name kept/total and the cap: {layer}"
    );
    Ok(())
}

#[test]
fn skeletons_rank_hot_files_ahead_of_the_alphabet() -> TestResult {
    let dir = crowded("heat-rank")?;
    fs::write(dir.join("zz_hot.rs"), "pub fn hot() {}\n")?;
    git(&dir, &["add", "zz_hot.rs"])?;
    git(&dir, &["commit", "-m", "three"])?;
    let packet = run(&dir, Map::new());
    let layer = skeleton_layer(&packet);
    assert!(
        layer.contains("zz_hot.rs\n  pub fn hot()"),
        "a file git changed must outrank one it never touched: {layer}"
    );
    Ok(())
}

/// The task map's and the neighborhood's three answers, for the tests that time them.
#[cfg(unix)]
const LAYERS: [(&str, &str); 3] = [
    ("--for=", "for.json"),
    ("--callers=", "callers.json"),
    ("--callees=", "callees.json"),
];

/// Whether the fake's log shows three calls whose first answered before the second began.
#[cfg(unix)]
fn took_turns(args: &str) -> bool {
    let lines: Vec<&str> = args.lines().collect();
    let asked: Vec<usize> = (0..lines.len())
        .filter(|&at| lines[at].starts_with("--"))
        .collect();
    let first = asked.first().map(|&at| format!("done {}", lines[at]));
    let done = lines
        .iter()
        .position(|line| Some(line.to_string()) == first);
    asked.len() >= 3 && done.is_some_and(|done| asked.get(1).is_some_and(|&next| done < next))
}

/// Reruns `name` with PATH and HOME holding only a fake `ripwire` (a pinned install would win)
/// that answers each verb with a recorded ripwire 0.6.5 answer; `slow` makes each take 1 s.
#[cfg(unix)]
fn with_fake_ripwire(name: &str, slow: bool, answers: &[(&str, &str)]) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let dir = Scratch::new(&format!("yi-orient-{name}"))?;
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ripwire");
    let mut cases = String::new();
    for (verb, fixture) in answers {
        let path = fixtures.join(fixture);
        let (stream, code) = match fixture.ends_with(".txt") {
            true => (">&2", 1),
            false => ("", 0),
        };
        cases.push_str(&format!(
            "  {verb}*) /bin/cat '{}' {stream}; exit {code};;\n",
            path.display()
        ));
    }
    // A slow answer marks itself running for its second, and notes `overlap` when another was.
    let pause = match slow {
        true => {
            "d=$(/usr/bin/dirname \"$0\"); : > \"$d/running.$$\"\n\
                 for f in \"$d\"/running.*; do [ \"$f\" != \"$d/running.$$\" ] && echo overlap >> \"$d/args\"; done\n\
                 /bin/sleep 1; /bin/rm -f \"$d/running.$$\"; echo \"done $2\" >> \"$d/args\"\n"
        }
        false => "",
    };
    let ripwire = dir.join("ripwire");
    fs::write(
        &ripwire,
        format!(
            "#!/bin/sh\n[ -n \"$YI_WARM\" ] && exit 0\necho \"$2\" >> \"$(/usr/bin/dirname \"$0\")/args\"\n\
             {pause}case \"$2\" in\n{cases}esac\nexit 2\n"
        ),
    )?;
    fs::set_permissions(&ripwire, fs::Permissions::from_mode(0o755))?;
    // Incident: a fresh script's first exec stalled past a second under load; run it once here.
    yi_tools::command(&ripwire).env("YI_WARM", "1").output()?;
    let name = crate::exact_path(module_path!(), name);
    let rerun = yi_tools::command(std::env::current_exe()?)
        .args(["--exact", &name])
        .env("PATH", &*dir)
        .env("HOME", &*dir)
        .env("YI_FAKE_RIPWIRE", &*dir)
        .output()?;
    let stdout = String::from_utf8_lossy(&rerun.stdout);
    assert!(
        rerun.status.success() && stdout.contains("1 passed"),
        "{stdout}"
    );
    Ok(())
}

fn ask(dir: &Path, key: &str, value: &str) -> String {
    let mut input = Map::new();
    input.insert(key.to_owned(), json!(value));
    run(dir, input)
}

/// Once a repository's index answered, the task map and the neighborhood's callers and callees are
/// asked at once: the fake notes each answer that ran beside another, and each takes 1 s.
#[cfg(unix)]
#[test]
fn the_ripwire_layers_are_asked_at_once() -> TestResult {
    const NAME: &str = "the_ripwire_layers_are_asked_at_once";
    let Some(dir) = std::env::var_os("YI_FAKE_RIPWIRE") else {
        return with_fake_ripwire(NAME, true, &LAYERS);
    };
    let dir = Path::new(&dir);
    ask(dir, "task", "warm the index");
    fs::remove_file(dir.join("args"))?;
    let mut input = Map::new();
    input.insert("task".to_owned(), json!("change what alpha returns"));
    input.insert("symbol".to_owned(), json!("alpha"));
    let started = std::time::Instant::now();
    let packet = run(dir, input);
    let took = started.elapsed();
    let overlaps = fs::read_to_string(dir.join("args"))?
        .matches("overlap")
        .count();
    assert!(
        overlaps >= 2,
        "the three layers ran {overlaps} beside another"
    );
    assert!(
        packet.contains("src/lib.rs:5  pub fn caller() -> u32"),
        "{packet}"
    );
    assert!(
        packet.contains("callers of alpha: 2, matched by name"),
        "{packet}"
    );
    assert!(packet.contains("  other src/beta.rs:2"), "{packet}");
    assert!(packet.contains("callees of alpha: 1"), "{packet}");
    assert!(took < std::time::Duration::from_millis(1800), "{took:?}");
    Ok(())
}

/// Incident: a cold repository's first packet asked three layers at once, and each built the same
/// index; until one has answered, the calls take turns.
#[cfg(unix)]
#[test]
fn a_cold_repositorys_ripwire_calls_take_turns() -> TestResult {
    const NAME: &str = "a_cold_repositorys_ripwire_calls_take_turns";
    let Some(dir) = std::env::var_os("YI_FAKE_RIPWIRE") else {
        return with_fake_ripwire(NAME, true, &LAYERS);
    };
    let dir = Path::new(&dir);
    let mut input = Map::new();
    input.insert("task".to_owned(), json!("change what alpha returns"));
    input.insert("symbol".to_owned(), json!("alpha"));
    let packet = run(dir, input);
    let args = fs::read_to_string(dir.join("args"))?;
    assert!(packet.contains("callees of alpha: 1"), "{packet}");
    assert!(
        took_turns(&args),
        "the first call had not answered when the next began:\n{args}"
    );
    Ok(())
}

/// A cold repository whose first answer is a refusal is warm after it: the two calls queued behind
/// it run at once, rather than every later packet taking turns for the process's life.
#[cfg(unix)]
#[test]
fn a_refused_first_answer_still_warms_the_repository() -> TestResult {
    const NAME: &str = "a_refused_first_answer_still_warms_the_repository";
    let Some(dir) = std::env::var_os("YI_FAKE_RIPWIRE") else {
        let refusals = [
            ("--for=", "callers-miss.txt"),
            ("--callers=", "callers-miss.txt"),
            ("--callees=", "callers-miss.txt"),
        ];
        return with_fake_ripwire(NAME, true, &refusals);
    };
    let dir = Path::new(&dir);
    let mut input = Map::new();
    input.insert("task".to_owned(), json!("change what alpha returns"));
    input.insert("symbol".to_owned(), json!("alpha"));
    run(dir, input);
    let args = fs::read_to_string(dir.join("args"))?;
    assert!(
        args.contains("overlap"),
        "the calls after a refused first one still took turns:\n{args}"
    );
    Ok(())
}

/// A cancelled packet on a cold repository starts no ripwire after the cancel, and leaves the
/// repository cold: the waiting calls hear the cancel, and the next packet still takes turns.
#[cfg(unix)]
#[test]
fn a_cancel_reaches_the_calls_waiting_on_a_cold_repository() -> TestResult {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    const NAME: &str = "a_cancel_reaches_the_calls_waiting_on_a_cold_repository";
    let Some(dir) = std::env::var_os("YI_FAKE_RIPWIRE") else {
        return with_fake_ripwire(NAME, true, &LAYERS);
    };
    let dir = Path::new(&dir);
    let flag = Arc::new(AtomicBool::new(false));
    let mut context = ToolContext::new(dir.to_path_buf());
    let seen = Arc::clone(&flag);
    context.cancelled = Arc::new(move || seen.load(Ordering::SeqCst));
    let cancel = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        flag.store(true, Ordering::SeqCst);
    });
    let mut input = Map::new();
    input.insert("task".to_owned(), json!("change what alpha returns"));
    input.insert("symbol".to_owned(), json!("alpha"));
    GetContextTool.execute(input, &context);
    cancel.join().map_err(|_| "the cancel thread panicked")?;
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let args = fs::read_to_string(dir.join("args"))?;
    let asked = args.lines().filter(|line| line.starts_with("--")).count();
    assert_eq!(asked, 1, "calls started after the cancel:\n{args}");
    // The killed first run built no index, so the next packet still takes turns.
    fs::remove_file(dir.join("args"))?;
    let mut input = Map::new();
    input.insert("task".to_owned(), json!("change what alpha returns"));
    input.insert("symbol".to_owned(), json!("alpha"));
    run(dir, input);
    let args = fs::read_to_string(dir.join("args"))?;
    assert!(
        took_turns(&args),
        "a cancelled cold run left the repository warm:\n{args}"
    );
    Ok(())
}

/// Ripwire's own cuts reach the model at the cut: its byte budget names the call that widens it,
/// and its relevance floor says how many symbols scored, down to none.
#[cfg(unix)]
#[test]
fn the_task_map_names_ripwires_own_cuts() -> TestResult {
    const NAME: &str = "the_task_map_names_ripwires_own_cuts";
    let Some(dir) = std::env::var_os("YI_FAKE_RIPWIRE") else {
        let answers = [
            ("--for=capped", "for-capped.json"),
            ("--for=nothing", "for-nothing-scored.json"),
            ("--for=", "for.json"),
        ];
        return with_fake_ripwire(NAME, false, &answers);
    };
    let dir = Path::new(&dir);
    let capped = ask(dir, "task", "capped streaming bold split");
    assert!(
        capped.contains("[task map: 30 of 40 signatures, cut at ripwire's byte budget — bash: ripwire . --for='capped streaming bold split' --json --token-budget=7000]"),
        "{capped}"
    );
    assert!(
        capped.contains("crates/tui/src/app/stream.rs:466  pub(super) fn commit_prose"),
        "{capped}"
    );
    // The suggested command is pasted into a shell, so a task with a quote must survive sh.
    let quoted = ask(dir, "task", "capped: a session's lane");
    let pasted = quoted
        .split("bash: ripwire . --for=")
        .nth(1)
        .and_then(|rest| rest.split(" --json").next())
        .ok_or(quoted.clone())?;
    let echoed = yi_tools::command("/bin/sh")
        .args(["-c", &format!("printf %s {pasted}")])
        .output()?;
    assert_eq!(
        String::from_utf8_lossy(&echoed.stdout),
        "capped: a session's lane"
    );
    let floor = ask(dir, "task", "change what alpha returns");
    assert!(
        floor.contains(
            "[task map — relevance floor: kept 3 of 40 - the other 37 scored zero on this query"
        ),
        "{floor}"
    );
    let none = ask(dir, "task", "nothing like this here");
    assert!(
        none.contains("[task map — relevance floor: kept 0 of 40"),
        "{none}"
    );
    let untasked = run(dir, Map::new());
    assert!(
        untasked.contains("## task map\nnot asked: pass task="),
        "{untasked}"
    );
    Ok(())
}

/// A symbol ripwire cannot find keeps its did-you-mean, so the next call is the right name.
#[cfg(unix)]
#[test]
fn a_missed_symbol_keeps_ripwires_suggestion() -> TestResult {
    const NAME: &str = "a_missed_symbol_keeps_ripwires_suggestion";
    let Some(dir) = std::env::var_os("YI_FAKE_RIPWIRE") else {
        let answers = [
            ("--callers=", "callers-miss.txt"),
            ("--callees=", "callers-miss.txt"),
        ];
        return with_fake_ripwire(NAME, false, &answers);
    };
    let missed = ask(Path::new(&dir), "symbol", "alpha2");
    assert!(missed.contains("(did you mean 'alpha'?)"), "{missed}");
    assert!(missed.contains("PARTIAL"), "{missed}");
    Ok(())
}

/// Incident: `crate::app::stream::commit_prose` missed though `commit_prose` is found; a path is
/// cut to the name, or to `Type::name` where a type owns it.
#[cfg(unix)]
#[test]
fn a_path_qualified_symbol_asks_ripwire_by_its_last_names() -> TestResult {
    const NAME: &str = "a_path_qualified_symbol_asks_ripwire_by_its_last_names";
    let Some(dir) = std::env::var_os("YI_FAKE_RIPWIRE") else {
        let answers = [
            ("--callers=", "callers.json"),
            ("--callees=", "callees.json"),
        ];
        return with_fake_ripwire(NAME, false, &answers);
    };
    let dir = Path::new(&dir);
    ask(dir, "symbol", "crate::app::stream::commit_prose");
    ask(
        dir,
        "symbol",
        "yi_tools::hashline::tool::HashlineEditTool::execute",
    );
    let asked = fs::read_to_string(dir.join("args"))?;
    assert!(asked.contains("--callers=commit_prose\n"), "{asked}");
    assert!(
        asked.contains("--callers=HashlineEditTool::execute\n"),
        "{asked}"
    );
    Ok(())
}

/// Twenty rows a side are shown: `draft` has exactly twenty callers and shows them all;
/// `journal_path` has twenty-one, and the cut names the call that lists every one.
#[cfg(unix)]
#[test]
fn the_neighborhood_names_its_row_cap_at_the_limit_plus_one() -> TestResult {
    const NAME: &str = "the_neighborhood_names_its_row_cap_at_the_limit_plus_one";
    let Some(dir) = std::env::var_os("YI_FAKE_RIPWIRE") else {
        let answers = [
            ("--callers=draft", "callers-at-cap.json"),
            ("--callees=draft", "callees-at-cap.json"),
            ("--callers=journal_path", "callers-past-cap.json"),
            ("--callees=journal_path", "callees-past-cap.json"),
        ];
        return with_fake_ripwire(NAME, false, &answers);
    };
    let dir = Path::new(&dir);
    let at = ask(dir, "symbol", "draft");
    assert!(!at.contains("rows, cap 20"), "{at}");
    assert!(at.contains("callees of draft: 18"), "{at}");
    let past = ask(dir, "symbol", "journal_path");
    assert!(
        past.contains("[callers: 20 of 21 rows, cap 20 — bash: ripwire . --callers='journal_path' --json --limit=21]"),
        "{past}"
    );
    assert!(past.contains("callees of journal_path: 2"), "{past}");
    let section = past
        .split("callers of journal_path")
        .nth(1)
        .unwrap_or_default();
    let shown = section
        .lines()
        .take_while(|line| !line.starts_with('['))
        .skip(1);
    assert_eq!(
        shown.filter(|line| line.starts_with("  ")).count(),
        20,
        "{past}"
    );
    Ok(())
}

/// Ripwire's real answer for a type is no call either way, which says nothing about its uses.
#[cfg(unix)]
#[test]
fn a_type_with_no_calls_points_at_grep() -> TestResult {
    const NAME: &str = "a_type_with_no_calls_points_at_grep";
    let Some(dir) = std::env::var_os("YI_FAKE_RIPWIRE") else {
        let answers = [
            ("--callers=", "callers-type.json"),
            ("--callees=", "callees-type.json"),
        ];
        return with_fake_ripwire(NAME, false, &answers);
    };
    let near = ask(Path::new(&dir), "symbol", "HashlineEditTool");
    assert!(
        near.contains("uses of HashlineEditTool: absent: ripwire --uses="),
        "{near}"
    );
    assert!(
        near.contains(
            "[HashlineEditTool: no call or use found; grep -rn 'HashlineEditTool' to verify]"
        ),
        "{near}"
    );
    Ok(())
}

/// An exit-0 answer the seam cannot read is named absent per layer, never zero rows: shape drift
/// is not proof that no call exists.
#[cfg(unix)]
#[test]
fn an_unreadable_neighborhood_answer_is_absent_not_clean() -> TestResult {
    const NAME: &str = "an_unreadable_neighborhood_answer_is_absent_not_clean";
    let Some(dir) = std::env::var_os("YI_FAKE_RIPWIRE") else {
        let answers = [
            ("--callers=", "callers-shape.json"),
            ("--callees=", "callers-shape.json"),
        ];
        return with_fake_ripwire(NAME, false, &answers);
    };
    let near = ask(Path::new(&dir), "symbol", "alpha");
    assert!(
        near.contains("absent: the answer named no callers rows"),
        "{near}"
    );
    assert!(!near.contains("no call found either way"), "{near}");
    Ok(())
}

/// `justfile` and `Justfile` are one file on APFS and two on Linux; either way one gate.
#[test]
fn a_gate_command_is_listed_once() -> TestResult {
    let dir = fixture("one-gate")?;
    fs::write(dir.join("justfile"), "check:\n")?;
    fs::write(dir.join("Justfile"), "check:\n")?;
    let packet = run(&dir, Map::new());
    assert_eq!(packet.matches("just check  (").count(), 1, "{packet}");
    Ok(())
}

#[test]
fn paths_scopes_skeletons_to_requested_directories_and_files() -> TestResult {
    let dir = fixture("scoped-paths")?;
    fs::create_dir_all(dir.join("area_a"))?;
    fs::create_dir_all(dir.join("area_b"))?;
    fs::write(dir.join("area_a/one.rs"), "pub fn in_a() {}\n")?;
    fs::write(dir.join("area_b/two.rs"), "pub fn in_b() {}\n")?;
    let mut input = Map::new();
    input.insert("paths".to_owned(), json!(["area_a", "area_typo"]));
    let packet = run(&dir, input);
    let layer = skeleton_layer(&packet);
    assert!(layer.contains("area_a/one.rs"), "{layer}");
    assert!(
        layer.contains("[paths: area_typo not found, skipped]"),
        "{layer}"
    );
    assert!(!layer.contains("area_b/two.rs"), "{layer}");
    assert!(
        packet.contains("## git change heat\nnot asked: pass include=[\"heat\"]"),
        "{packet}"
    );
    Ok(())
}

#[test]
fn focused_packet_includes_heat_when_explicitly_requested() -> TestResult {
    let dir = fixture("include-heat")?;
    let mut input = Map::new();
    input.insert("paths".to_owned(), json!(["alpha.rs"]));
    input.insert("include".to_owned(), json!(["heat"]));
    let packet = run(&dir, input);
    assert!(packet.contains("   2  alpha.rs"), "{packet}");
    Ok(())
}

#[cfg(unix)]
#[test]
fn type_uses_affected_tests_and_slices_reach_packet_and_program_value() -> TestResult {
    const NAME: &str = "type_uses_affected_tests_and_slices_reach_packet_and_program_value";
    let Some(dir) = std::env::var_os("YI_FAKE_RIPWIRE") else {
        let answers = [
            ("--for=", "for.json"),
            ("--callers=", "callers-type.json"),
            ("--callees=", "callees-type.json"),
            ("--uses=", "uses.xml"),
            ("--affected=", "affected.xml"),
        ];
        return with_fake_ripwire(NAME, false, &answers);
    };
    let dir = Path::new(&dir);
    let mut input = Map::new();
    input.insert("task".to_owned(), json!("change what alpha returns"));
    input.insert("task".to_owned(), json!("change what alpha returns"));
    input.insert("symbols".to_owned(), json!(["text_output"]));
    input.insert("include".to_owned(), json!(["tests"]));
    let mut context = ToolContext::new(dir.to_path_buf());
    context.program = true;
    let (text, value) = run_in(&context, input);
    assert!(text.contains("uses of text_output:"), "{text}");
    assert!(text.contains("## affected tests"), "{text}");
    assert!(text.contains("crates/tools/tests/spell.rs"), "{text}");
    assert!(text.contains("## partition slices"), "{text}");
    assert!(text.contains("local://src/lib.rs#L1-44"), "{text}");
    assert!(text.contains("[partition slices: 20 of "), "{text}");
    let value = value.ok_or("missing program value")?;
    let slices = value["slices"].as_array().ok_or("missing slices")?;
    assert!(!slices.is_empty(), "{value}");
    let tests = value["tests"].as_array().ok_or("missing tests")?;
    assert!(
        tests
            .iter()
            .any(|t| t.as_str() == Some("crates/tools/tests/spell.rs")),
        "{value}"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn deny_read_hides_walled_paths_from_ripwire_layers_and_slices() -> TestResult {
    const NAME: &str = "deny_read_hides_walled_paths_from_ripwire_layers_and_slices";
    let Some(dir) = std::env::var_os("YI_FAKE_RIPWIRE") else {
        let answers = [
            ("--for=", "for.json"),
            ("--callers=", "callers.json"),
            ("--callees=", "callees.json"),
        ];
        return with_fake_ripwire(NAME, false, &answers);
    };
    let dir = Path::new(&dir);
    let mut input = Map::new();
    input.insert("task".to_owned(), json!("change what alpha returns"));
    input.insert("symbol".to_owned(), json!("alpha"));
    let mut context = ToolContext::new(dir.to_path_buf());
    context.deny_read = vec![dir.join("src/beta.rs")];
    context.program = true;
    let (text, value) = run_in(&context, input);
    assert!(!text.contains("src/beta.rs"), "walled path leaked: {text}");
    assert!(text.contains("walled path(s) hidden"), "{text}");
    let value = value.ok_or("missing program value")?;
    let serialized = value.to_string();
    assert!(
        !serialized.contains("src/beta.rs"),
        "walled path leaked into ContextValue: {serialized}"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn deny_read_hides_repo_relative_paths_when_run_from_a_subdirectory() -> TestResult {
    const NAME: &str = "deny_read_hides_repo_relative_paths_when_run_from_a_subdirectory";
    let Some(dir) = std::env::var_os("YI_FAKE_RIPWIRE") else {
        let answers = [
            ("--for=", "for.json"),
            ("--callers=", "callers.json"),
            ("--callees=", "callees.json"),
        ];
        return with_fake_ripwire(NAME, false, &answers);
    };
    let dir = Path::new(&dir);
    fs::create_dir_all(dir.join(".git"))?;
    fs::create_dir_all(dir.join("sub"))?;
    let mut input = Map::new();
    input.insert("task".to_owned(), json!("change what alpha returns"));
    input.insert("symbol".to_owned(), json!("alpha"));
    let mut context = ToolContext::new(dir.join("sub"));
    context.deny_read = vec![dir.join("src/beta.rs")];
    context.program = true;
    let (text, value) = run_in(&context, input);
    assert!(!text.contains("src/beta.rs"), "walled path leaked: {text}");
    let value = value.ok_or("missing program value")?;
    assert!(!value.to_string().contains("src/beta.rs"), "{value}");
    Ok(())
}

#[cfg(unix)]
#[test]
fn deny_read_withholds_symbol_bodies_and_says_why() -> TestResult {
    const NAME: &str = "deny_read_withholds_symbol_bodies_and_says_why";
    let Some(dir) = std::env::var_os("YI_FAKE_RIPWIRE") else {
        return with_fake_ripwire(NAME, false, &[("--expand=", "expand-walled.xml")]);
    };
    let dir = Path::new(&dir);
    let mut input = Map::new();
    input.insert("symbols".to_owned(), json!(["alpha"]));
    input.insert("include".to_owned(), json!(["bodies"]));
    let mut context = ToolContext::new(dir.to_path_buf());
    context.deny_read = vec![dir.join("src/beta.rs")];
    let (text, _) = run_in(&context, input);
    assert!(
        !text.contains("walled_secret_body"),
        "walled body leaked: {text}"
    );
    assert!(
        text.contains("withheld while deny_read walls paths"),
        "{text}"
    );
    Ok(())
}

/// Nine named files reach `--affected` as eight, and the layer names the cap that cut the ninth.
#[cfg(unix)]
#[test]
fn affected_tests_name_their_target_cap_at_the_limit_plus_one() -> TestResult {
    const NAME: &str = "affected_tests_name_their_target_cap_at_the_limit_plus_one";
    let Some(dir) = std::env::var_os("YI_FAKE_RIPWIRE") else {
        return with_fake_ripwire(NAME, false, &[("--affected=", "affected.xml")]);
    };
    let dir = Path::new(&dir);
    let traced = |count: usize| -> Result<String, Box<dyn Error>> {
        let names: Vec<String> = (0..count).map(|n| format!("t{n}.rs")).collect();
        for name in &names {
            fs::write(dir.join(name), "pub fn t() {}\n")?;
        }
        let mut input = Map::new();
        input.insert("paths".to_owned(), json!(names));
        input.insert("include".to_owned(), json!(["tests"]));
        Ok(run(dir, input))
    };
    let at = traced(8)?;
    assert!(!at.contains("[affected tests: traced from"), "{at}");
    let past = traced(9)?;
    let notice = "[affected tests: traced from 8 of 9 target files, cap 8 — pass paths=";
    assert!(past.contains(notice), "{past}");
    Ok(())
}

/// Ripwire's own budgets cut recalled docs and packed bodies; recorded from ripwire 0.6.5 with
/// `--max-tokens=300` and `--token-budget=1500`, and each cut is named with the call past it.
#[cfg(unix)]
#[test]
fn ripwires_doc_and_body_cuts_are_named() -> TestResult {
    const NAME: &str = "ripwires_doc_and_body_cuts_are_named";
    let Some(dir) = std::env::var_os("YI_FAKE_RIPWIRE") else {
        let answers = [
            ("--for=", "for.json"),
            ("--pack-task=", "pack-task-capped.json"),
            ("--recall=", "recall-capped.out"),
        ];
        return with_fake_ripwire(NAME, false, &answers);
    };
    let mut input = Map::new();
    input.insert("task".to_owned(), json!("cut output ceiling"));
    input.insert("include".to_owned(), json!(["bodies", "docs"]));
    let packet = run(Path::new(&dir), input);
    let recall =
        "[recall: 1 of 6 doc files, cut at ripwire's token budget — bash: ripwire . --recall=";
    assert!(packet.contains(recall), "{packet}");
    let bodies =
        "[symbol bodies: 1 of 6, cut at ripwire's byte budget — bash: ripwire . --pack-task=";
    assert!(packet.contains(bodies), "{packet}");
    assert!(
        packet.contains("src/lib.rs:195\nfn view_inner("),
        "{packet}"
    );
    Ok(())
}

fn wide_fixture(tag: &str) -> Result<Scratch, Box<dyn Error>> {
    let dir = fixture(tag)?;
    let body: String = (0..12)
        .map(|n| format!("pub fn a_rather_long_generated_function_name_{n:02}() {{}}\n"))
        .collect();
    for index in 0..30 {
        fs::write(dir.join(format!("wide{index:02}.rs")), &body)?;
    }
    Ok(dir)
}

/// Three full layers at a third of the budget each overflow it, so the packet's own cut speaks.
#[test]
fn a_budget_below_the_default_bounds_the_whole_packet_and_says_so() -> TestResult {
    let dir = wide_fixture("budget-small")?;
    for index in 0..15 {
        let name = format!("heat{index:02}_a_name_long_enough_to_fill_the_heat_layer_rows.txt");
        fs::write(dir.join(&name), "hot\n")?;
        git(&dir, &["add", &name])?;
    }
    git(&dir, &["commit", "-m", "heat"])?;
    let row = |n: usize| {
        format!(
            "{{\"fingerprint\":\"fp-{n}\",\"title\":\"{}\"}}\n",
            "x".repeat(150)
        )
    };
    fs::write(
        dir.join(".yi/mining/issues.jsonl"),
        (0..10).map(row).collect::<String>(),
    )?;
    let mut input = Map::new();
    input.insert("budget".to_owned(), json!(2_000));
    let packet = run(&dir, input);
    let layer = skeleton_layer(&packet);
    assert!(layer.len() <= 2_000 / 3 + 64, "{}: {layer}", layer.len());
    let (kept, notice) = packet
        .rsplit_once("\n[packet: ")
        .ok_or("no packet notice")?;
    assert!(
        notice.starts_with(&format!("{} of ", kept.len())),
        "{notice}"
    );
    assert!(
        notice.contains(" bytes, budget 2000; pass budget up to 64000"),
        "{notice}"
    );
    assert!(kept.len() <= 2_000, "{} bytes: {packet}", kept.len());
    Ok(())
}

#[test]
fn a_budget_above_the_default_keeps_a_layer_past_four_kilobytes() -> TestResult {
    let dir = wide_fixture("budget-large")?;
    let mut input = Map::new();
    input.insert("budget".to_owned(), json!(30_000));
    let packet = run(&dir, input);
    let layer = skeleton_layer(&packet);
    assert!(layer.len() > 4_000, "{}: {layer}", layer.len());
    assert!(!packet.contains("[packet: "), "{packet}");
    Ok(())
}

struct Stub(bool);

impl SemanticProvider for Stub {
    fn neighborhood(
        &self,
        _symbols: &[String],
        _dropped_symbols: usize,
        _repo_root: &Path,
        _context: &ToolContext,
    ) -> Result<SemanticNeighborhood, String> {
        if self.0 {
            return Err("no semantic provider".into());
        }
        Ok(SemanticNeighborhood {
            body: "semantic definition and references".into(),
            files: vec!["alpha.rs".into()],
            slices: Vec::new(),
            complete: false,
        })
    }
}

fn routed(root: &Path, input: Map<String, Value>, fallback: bool, stub: Stub) -> String {
    let output = RoutedGetContextTool::new(std::sync::Arc::new(stub), fallback)
        .execute(input, &ToolContext::new(root.to_path_buf()));
    output
        .result
        .content
        .iter()
        .map(|content| match content {
            Content::Text { text, .. } => text.clone(),
            _ => String::new(),
        })
        .collect()
}

#[cfg(unix)]
#[test]
fn auto_context_combines_lsp_semantics_with_ripwire_coverage() -> TestResult {
    const NAME: &str = "auto_context_combines_lsp_semantics_with_ripwire_coverage";
    let Some(dir) = std::env::var_os("YI_FAKE_RIPWIRE") else {
        return with_fake_ripwire(NAME, false, &LAYERS);
    };
    let packet = routed(
        Path::new(&dir),
        Map::from_iter([("symbol".into(), json!("alpha"))]),
        true,
        Stub(false),
    );
    assert!(
        packet.contains("[lsp]\nsemantic definition and references"),
        "{packet}"
    );
    assert!(packet.contains("[ripwire coverage]"), "{packet}");
    assert!(packet.contains("callees of alpha: 1"), "{packet}");
    Ok(())
}

#[test]
fn lsp_only_context_does_not_fall_back_to_ripwire() -> TestResult {
    let dir = fixture("lsp-only")?;
    let packet = routed(
        &dir,
        Map::from_iter([("symbol".into(), json!("alpha"))]),
        false,
        Stub(true),
    );
    assert!(packet.contains("absent: no semantic provider"), "{packet}");
    assert!(!packet.contains("[ripwire coverage]"), "{packet}");
    assert!(!packet.contains("callees of alpha"), "{packet}");
    Ok(())
}
