//! `yi.recipes` on a real kernel, real trees and a repository git built: the fake host in
//! `python/yi_runtime/tests/test_recipes.py` holds the arithmetic, this holds the verbs it leans on.
use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;

use yi_runtime::{HostRegistry, KernelService, KernelServiceOptions};
use yi_tools::{CancelFlag, KernelBridge};

use crate::git_lane::git;
use crate::scratch::Scratch;
use crate::support;

type TestResult = Result<(), Box<dyn Error>>;

struct Rig {
    _root: Scratch,
    family: support::Family,
    ended: Arc<std::sync::Mutex<Vec<String>>>,
    repo: PathBuf,
    service: Arc<KernelService>,
}

fn rig(tag: &str) -> Result<Rig, Box<dyn Error>> {
    let root = Scratch::new(&format!("yi-recipes-{tag}"))?;
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo)?;
    git(&repo, &["init", "-q", "-b", "main"])?;
    let lines: Vec<String> = (0..40).map(|n| format!("line {n}")).collect();
    std::fs::write(repo.join("lib.txt"), lines.join("\n") + "\n")?;
    std::fs::write(repo.join("flag.txt"), "fine\n")?;
    git(&repo, &["add", "-A"])?;
    git(&repo, &["commit", "-q", "-m", "first"])?;
    let store = support::memory_store("recipes");
    let family = support::family(root.to_path_buf(), repo.clone(), store, Some("true"));
    let wall = yi_runtime::Wall::default();
    let trees = Arc::clone(&family.host) as Arc<dyn yi_runtime::fetch::MemberTrees>;
    let resolver = yi_runtime::fetch::Resolver::new(repo.clone(), wall).with_member_trees(trees);
    let resolver = Arc::new(resolver);
    family.host.set_resolver(Arc::clone(&resolver));
    let mut registry = HostRegistry::default();
    family.host.register(&mut registry);
    registry.register("recipe.approve", |_payload| {
        Box::pin(async {
            Ok(serde_json::Map::from_iter([(
                "approved".to_owned(),
                true.into(),
            )]))
        })
    });
    // The production handler is crate-private; this serves the same resolver's text.
    registry.register("fetch", move |payload| {
        let resolver = Arc::clone(&resolver);
        Box::pin(async move {
            let url = payload.get("url").and_then(|url| url.as_str());
            let url: yi_types::url::Url = (url.ok_or("fetch needs a url")?)
                .parse()
                .map_err(|error| format!("{error}"))?;
            let fetched = resolver.fetch(&url).map_err(|error| error.to_string())?;
            let mut reply = serde_json::Map::new();
            reply.insert("text".to_owned(), fetched.text.into());
            Ok(reply)
        })
    });
    let ended: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let told = Arc::clone(&ended);
    registry.register("program.done", move |payload| {
        let told = Arc::clone(&told);
        Box::pin(async move {
            let said = serde_json::Value::Object(payload).to_string();
            told.lock().map_err(|_| "poisoned")?.push(said);
            Ok(serde_json::Map::new())
        })
    });
    registry.register_exec((repo.clone(), None), || Ok(None), None);
    let service = Arc::new(KernelService::new(KernelServiceOptions {
        cwd: repo.clone(),
        home: std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default(),
        session_dir: None,
        family_dir: None,
        host: Arc::new(registry),
        on_restore: None,
        on_boot: None,
        sandbox: None,
        snapshot_key: None,
        per_session_state: false,
        cell_ceiling: None,
    }));
    Ok(Rig {
        _root: root,
        family,
        ended,
        repo,
        service,
    })
}

impl Rig {
    async fn cell(&self, code: &str) -> Result<String, Box<dyn Error>> {
        let (service, code) = (Arc::clone(&self.service), code.to_owned());
        let outcome = tokio::task::spawn_blocking(move || {
            let cancelled: CancelFlag = Arc::new(|| false);
            KernelBridge::execute_cell(service.as_ref(), &code, "", &cancelled, None)
        })
        .await??;
        Ok(format!("{:?}", outcome.result))
    }

    fn commit(&self, file: &str, text: &str, subject: &str) -> Result<String, Box<dyn Error>> {
        std::fs::write(self.repo.join(file), text)?;
        git(&self.repo, &["commit", "-q", "-am", subject])?;
        Ok(git(&self.repo, &["rev-parse", "HEAD"])?.trim().to_owned())
    }
}

/// Dies with the halving inverted, a probe cut at the wrong commit, or a fork left behind.
#[tokio::test]
#[ignore = "tier-2 journey: `just journeys`"]
async fn bisect_names_the_commit_that_broke_a_check_and_leaves_no_fork() -> TestResult {
    let rig = rig("bisect")?;
    let good = git(&rig.repo, &["rev-parse", "HEAD"])?.trim().to_owned();
    rig.commit("lib.txt", "one\n", "an innocent change")?;
    rig.commit("lib.txt", "two\n", "another")?;
    let broke = rig.commit("flag.txt", "bad\n", "break the flag")?;
    rig.commit("lib.txt", "three\n", "after the break")?;
    rig.commit("lib.txt", "four\n", "and again")?;
    let said = rig
        .cell(&format!(
            "import yi\nb = await yi.recipes.bisect('grep -q fine flag.txt', good='{good}')\nprint('found', b.commit, '|', b.subject, '|', b.changed, '|', b.checks)"
        ))
        .await?;
    assert!(
        said.contains(&format!("found {broke} | break the flag |")),
        "{said}"
    );
    assert!(said.contains("flag.txt"), "what it changed: {said}");
    let trees = git(&rig.repo, &["worktree", "list", "--porcelain"])?;
    assert!(
        !trees.contains("/.yi/forks/"),
        "every probe's fork is gone: {trees}"
    );
    rig.service.dispose().await;
    Ok(())
}

/// Dies with a mutant that is not the change minus one hunk: an uncommitted change that does not
/// reach a fork of a fork, or a hunk that does not come back out, reads as every hunk unnoticed.
#[tokio::test]
#[ignore = "tier-2 journey: `just journeys`"]
async fn refute_returns_only_the_hunk_the_check_does_not_notice() -> TestResult {
    let rig = rig("refute")?;
    let mut lines: Vec<String> = (0..40).map(|n| format!("line {n}")).collect();
    lines[2] = "covered".to_owned();
    lines[30] = "nobody checks this".to_owned();
    std::fs::write(rig.repo.join("lib.txt"), lines.join("\n") + "\n")?;
    let said = rig
        .cell(
            "import yi\nt = await rlm.tree().fork('change')\nr = await yi.recipes.refute(t, 'grep -q covered lib.txt')\nprint('unnoticed', [(row['path'], row['line']) for row in r.unnoticed], '| tried', r.tried, '| untried', r.untried)",
        )
        .await?;
    assert!(
        said.contains("unnoticed [('lib.txt', 28)] | tried 2 | untried []"),
        "{said}"
    );
    rig.service.dispose().await;
    Ok(())
}

/// Dies with a probe that is not the base plus the named tests: a rewind that leaves the change in
/// reads every test as passing without it, and one that drops a new test file reads as red for want of it.
#[tokio::test]
#[ignore = "tier-2 journey: `just journeys`"]
async fn both_proves_red_then_green_and_absent_names_what_is_left() -> TestResult {
    let rig = rig("both")?;
    std::fs::write(rig.repo.join("flag.txt"), "fixed\n")?;
    std::fs::create_dir_all(rig.repo.join("tests"))?;
    std::fs::write(rig.repo.join("tests/flag.sh"), "grep -q fixed flag.txt\n")?;
    let said = rig
        .cell(
            "t = await rlm.tree().fork('change')\nb = await t.both('[ ! -f tests/flag.sh ] || sh tests/flag.sh', ['tests/flag.sh'])\nprint('both', b.proven, b.before, b.after)\nidle = await t.both('true', ['tests/flag.sh'])\nprint('idle', idle.proven, idle.before)\ngone = await t.absent(['fine'])\nleft = await t.absent(['fixed'], skip=['tests'])\nprint('absent', gone.state, left.state, [(row['path'], row['line']) for row in left.rows])\nasync with await t.fork('scratch') as s:\n    pass\nprint('after', (await t.diff()).summary)",
        )
        .await?;
    assert!(said.contains("both True red green"), "{said}");
    assert!(
        said.contains("idle False green"),
        "a test that passes without the change proves nothing: {said}"
    );
    assert!(
        said.contains("absent green red [('flag.txt', 1)]"),
        "{said}"
    );
    assert!(
        said.contains("after 2 files differ"),
        "the tree itself is untouched: {said}"
    );
    let trees = git(&rig.repo, &["worktree", "list", "--porcelain"])?;
    assert_eq!(
        trees.matches("/.yi/forks/").count(),
        1,
        "only `change` is left: {trees}"
    );
    rig.service.dispose().await;
    Ok(())
}

/// A child that runs one shell command in its own tree and says it is done.
fn writer(command: &str) -> Vec<yi_types::message::AgentMessage> {
    let mut args = serde_json::Map::new();
    args.insert("command".to_owned(), command.into());
    let call = yi_ai::faux::faux_tool_call("call-1", "bash", args);
    let ran = yi_types::message::StopReason::ToolUse;
    vec![
        yi_ai::faux::faux_assistant_message(vec![call], ran),
        support::priced_reply("done", 0.0),
    ]
}

/// Dies with a worker that cannot take a copy of a fork, a fold that leaves the copy behind so the
/// writer cannot be reaped, or a test landed without being seen red: each reads as a fix that left
/// nothing, or one that proved nothing.
#[tokio::test]
#[ignore = "tier-2 journey: `just journeys`"]
async fn fix_lands_a_test_seen_red_then_the_change_in_a_fork_and_merges_nothing() -> TestResult {
    let rig = rig("fix")?;
    rig.family.host.gate_with("true".to_owned(), None);
    let proof = "[ -f tests/flag.sh ] && sh tests/flag.sh";
    let plan = serde_json::json!({
        "test": {"brief": "add tests/flag.sh", "read": ["local://flag.txt"], "proof": proof},
        "change": {"brief": "make flag.txt say fixed", "read": ["local://flag.txt"], "proof": proof},
    });
    rig.family
        .queue(vec![support::priced_reply(&plan.to_string(), 0.0)])?;
    rig.family.queue(writer(
        "mkdir -p tests && printf 'grep -q fixed flag.txt\\n' > tests/flag.sh",
    ))?;
    rig.family.queue(writer("printf 'fixed\\n' > flag.txt"))?;
    let said = rig
        .cell(
            "import yi\nr = await yi.recipes.fix('flag.txt must say fixed', area=['local://flag.txt'])\nprint('fix', r.claims, '| left', r.left, '|', r.summary)\nprint('fork', sorted((await r.tree.diff()).files))\nprint('self', (await rlm.tree().diff()).summary, '| kids', len(await rlm.list_subagents()))",
        )
        .await?;
    assert!(said.contains("'claim': 'red, then green'"), "{said}");
    assert!(said.contains("| left [] |"), "{said}");
    assert!(
        said.contains("flag.txt") && said.contains("tests/flag.sh"),
        "{said}"
    );
    assert!(
        said.contains("self 0 files differ | kids 0"),
        "nothing merged, every child reaped: {said}"
    );
    rig.service.dispose().await;
    Ok(())
}

/// Dies with a writer's copy folded from the commit under it: a finding on lines nobody committed,
/// the usual thing to review, came back "not fixed: it conflicted" on the file it was about.
#[tokio::test]
#[ignore = "tier-2 journey: `just journeys`"]
async fn answer_review_fixes_a_finding_on_an_uncommitted_line() -> TestResult {
    let rig = rig("review")?;
    rig.family.host.gate_with("true".to_owned(), None);
    std::fs::write(rig.repo.join("flag.txt"), "fine\nbroken\n")?;
    let verdict = serde_json::json!({"real": true, "reason": "line 2 is broken"});
    let edit = serde_json::json!({"brief": "make line 2 say fixed", "read": ["flag.txt"], "proof": "grep -q fixed flag.txt", "findings": [0]});
    let plan = serde_json::json!({"edits": [edit]});
    for answer in [verdict, plan] {
        rig.family
            .queue(vec![support::priced_reply(&answer.to_string(), 0.0)])?;
    }
    let write = "printf 'fine\\nfixed\\n' > flag.txt";
    rig.family.queue(writer(write))?;
    rig.family.queue(writer(write))?;
    let said = rig
        .cell("import yi\nfork = await rlm.tree().fork('answer-review')\nr = await yi.recipes.answer_review([{'path': 'flag.txt', 'line': 2, 'text': 'line 2 is broken'}], fork)\nprint('replies', r.replies)")
        .await?;
    assert!(said.contains("'fixed': True"), "{said}");
    rig.service.dispose().await;
    Ok(())
}

/// Dies with a shard the host cannot resolve, or a quote checked against text the host did not
/// serve: every real quote would be dropped and the answer would rest on nothing.
#[tokio::test]
#[ignore = "tier-2 journey: `just journeys`"]
async fn investigate_answers_from_a_quote_the_host_finds_on_its_line() -> TestResult {
    let rig = rig("investigate")?;
    let found = serde_json::json!({
        "answer": "line 7",
        "quotes": [
            {"url": "local://lib.txt#L1-40", "line": 8, "text": "line 7"},
            {"url": "local://lib.txt#L1-40", "line": 9, "text": "line 7"},
        ],
    });
    let concluded = serde_json::json!({"answer": "it is on line 8", "quotes": []});
    (rig.family).queue(vec![support::priced_reply(&found.to_string(), 0.0)])?;
    (rig.family).queue(vec![support::priced_reply(&concluded.to_string(), 0.0)])?;
    let said = rig
        .cell(
            "import yi\nr = await yi.recipes.investigate('where is line 7?', area=['local://lib.txt#L1-40'])\nprint('answer', r.answer, '|', [(q['line'], q['text']) for q in r.quotes], '|', r.read)",
        )
        .await?;
    assert!(
        said.contains("answer it is on line 8 | [(8, 'line 7')] | ['local://lib.txt#L1-40']"),
        "the quote on its line is kept and the one off it dropped: {said}"
    );
    rig.service.dispose().await;
    Ok(())
}

/// Dies with sites read from a search the host cannot run, a per-site proof that is green while
/// the old form is still there, or a change list that misses what a fork holds uncommitted.
#[tokio::test]
#[ignore = "tier-2 journey: `just journeys`"]
async fn sweep_changes_one_site_first_then_the_rest_and_proves_the_old_form_gone() -> TestResult {
    let rig = rig("sweep")?;
    rig.family.host.gate_with("true".to_owned(), None);
    std::fs::write(rig.repo.join("a.txt"), "let old_name = 1;\n")?;
    std::fs::write(
        rig.repo.join("b.txt"),
        "use old_name;\nlet old_names = 2;\n",
    )?;
    git(&rig.repo, &["add", "-A"])?;
    git(&rig.repo, &["commit", "-q", "-m", "two sites"])?;
    for file in ["a.txt", "b.txt"] {
        rig.family.queue(writer(&format!(
            "sed 's/old_name\\([ ;]\\)/new_name\\1/' {file} > {file}.new && mv {file}.new {file}"
        )))?;
    }
    let said = rig
        .cell(
            "import yi\nr = await yi.recipes.sweep('Rename old_name to new_name', old_form='old_name')\nprint('sweep', r.claims, '| left', r.left, '| asked', r.get('asked'))\nprint('changed', sorted(await yi.recipes.tasks.changed(r.tree)), '| self', (await rlm.tree().diff()).summary)",
        )
        .await?;
    assert!(
        said.contains("'claim': 'no tracked line holds `old_name`'"),
        "{said}"
    );
    assert!(said.contains("| left [] | asked None"), "{said}");
    assert!(
        said.contains("changed ['a.txt', 'b.txt'] | self 0 files differ"),
        "{said}"
    );
    rig.service.dispose().await;
    Ok(())
}

/// Dies with a program that stops when its cell returns, or one whose host requests hang until the
/// next cell: the hand-back would name work that never finishes and wakes no one.
#[tokio::test]
#[ignore = "tier-2 journey: `just journeys`"]
async fn do_goes_on_after_its_cell_returns_and_tells_the_host_when_it_ends() -> TestResult {
    let rig = rig("outlive")?;
    rig.family.host.gate_with("sleep 3".to_owned(), None);
    let handed = rig
        .cell(
            "import yi\nyi.recipes.tasks.ROOM = 0.5\nt = await rlm.tree().fork('slow')\nr = await yi.recipes.do(t)\nprint('handed', r.running, '|', r.summary)",
        )
        .await?;
    assert!(
        handed.contains("handed run1 | still working as 'run1'"),
        "{handed}"
    );
    let waited = async {
        while rig.ended.lock().is_ok_and(|ended| ended.is_empty()) {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(60), waited).await?;
    let ended = rig.ended.lock().map_err(|_| "poisoned")?.join("\n");
    assert!(
        ended.contains("\"name\":\"run1\"") && ended.contains("0 proven by tests, 0 left"),
        "{ended}"
    );
    let read = rig
        .cell("r = await yi.recipes.result('run1')\nprint('read', r.left, '|', r.tree.name)")
        .await?;
    assert!(read.contains("read [] | slow"), "{read}");
    rig.service.dispose().await;
    Ok(())
}
