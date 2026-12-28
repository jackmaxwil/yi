//! What a folder nobody trusted, a wall or a server gone wrong must not get past: each against the
//! scripted server, in the box a real one runs in.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_runtime::lsp_service::{Confined, LspService, Operation, Query, Refusal, Trust, typed};

use crate::lsp_life::{Folder, alive, until};
use crate::repo::{git, init_repo};

type Done = Result<(), Box<dyn Error>>;

/// Names the folder a copy of this test binary works in when a test needs a process of its own.
const COPY: &str = "LSP_TEST_COPY";

/// This test again, as a process of its own that works in `dir`.
fn copy(test: &str, dir: &Path) -> Result<std::process::Command, Box<dyn Error>> {
    let mut copy = yi_tools::command(std::env::current_exe()?);
    let name = format!("lsp_safety::{test}");
    copy.args(["--exact", &name, "--nocapture"]).env(COPY, dir);
    Ok(copy)
}

/// Dies with a strange folder's code run because its own files said it was a trusted project's.
#[test]
fn a_folder_cannot_answer_the_trust_question_itself() -> Done {
    let folder = Folder::new("trust")?;
    let base = folder.root.parent().ok_or("a parent")?;
    let good = base.join("good");
    init_repo(&good)?;
    git(&good, &["worktree", "add", "-q", "../lane"])?;
    let service = LspService::configured(None, &folder.home);
    service.answer_trust(&good, true)?;
    let trust = |name: &str| service.trust_of(&base.join(name));
    assert_eq!(trust("lane"), Trust::Trusted, "a lane of a trusted project");

    let strange = |name: &str, pointer: &str| -> Done {
        std::fs::create_dir_all(base.join(name))?;
        Ok(std::fs::write(base.join(name).join(".git"), pointer)?)
    };
    strange("points", "gitdir: ../good/.git\n")?;
    strange("copies", "gitdir: ../good/.git/worktrees/lane\n")?;
    std::fs::create_dir_all(base.join("links"))?;
    std::os::unix::fs::symlink("../lane/.git", base.join("links/.git"))?;
    assert_eq!(trust("links"), Trust::Unasked, "links");
    std::fs::create_dir_all(good.join("downloads/strange"))?;
    std::fs::rename(base.join("lane"), base.join("moved"))?;
    for name in ["points", "copies", "good/downloads/strange", "moved"] {
        assert_eq!(trust(name), Trust::Unasked, "{name}");
    }
    Ok(())
}

/// Dies with a server that ends itself in its box, where the process it was told to watch is
/// nowhere to be seen.
#[test]
fn no_server_is_told_to_watch_a_process_it_cannot_see() -> Done {
    let folder = Folder::new("watch")?;
    let service = folder.service(json!({
        "initialize": [{"record": true, "result": {"capabilities": {"hoverProvider": true}}}],
        "textDocument/hover": [{"echo": true}]
    }))?;
    service
        .ask(&folder.query(Operation::Hover))
        .map_err(|why| why.to_string())?;
    let asked = folder.heard(".fake.requests");
    let process = asked
        .first()
        .and_then(|asked| asked.pointer("/params/processId"));
    assert_eq!(process, Some(&Value::Null));
    Ok(())
}

/// Dies with a person's `PATH` that names a folder of the project, of the repository around the
/// session's folder or of the one its lane was cut from, starting a program found there.
#[test]
fn a_server_the_folder_brings_is_not_run_and_is_named() -> Done {
    if let Some(root) = std::env::var_os(COPY).map(PathBuf::from) {
        let config = json!({"servers": [{"name": "own", "language": "Own", "id": "own",
            "extensions": ["own"], "program": "yi-test-own-server"}]});
        let config = serde_json::from_value(config)?;
        let service = LspService::configured(Some(&config), &root.join("home"));
        let spot = yi_lsp::model::Spot {
            path: "a.own".to_owned(),
            line: 1,
            col: 1,
        };
        let said = service.ask(&Query::new(Operation::Hover, &spot, &root));
        println!(
            "said {}",
            said.err().map(|why| why.to_string()).unwrap_or_default()
        );
        let language = yi_lsp::registry::LANGUAGES.first().ok_or("no Rust")?;
        let language = yi_lsp::model::LanguageRef::Builtin(language);
        let program = Path::new("/usr/bin/true");
        let kept = yi_lsp::server::restricted_environment(&language, program, &root);
        // The later of two is the one the server gets.
        let path = kept.into_iter().rfind(|(key, _)| key == "PATH");
        println!("kept {:?}", path.ok_or("no PATH")?.1);
        return Ok(());
    }
    let folder = Folder::new("own")?;
    let (project, base) = (&folder.root, folder.root.parent().ok_or("a parent")?);
    let (bin, sub, lane) = (project.join("bin"), project.join("sub"), base.join("lane"));
    std::fs::create_dir_all(&bin)?;
    std::fs::create_dir_all(&sub)?;
    let own = bin.join("yi-test-own-server");
    std::fs::write(&own, "#!/bin/sh\ntouch \"$TMPDIR/ran\"\n")?;
    let mode: std::fs::Permissions = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&own, mode.clone())?;
    // A link to it from outside is the project's all the same.
    let link = base.join("link");
    std::os::unix::fs::symlink(&bin, &link)?;
    let run = |root: &Path, path: &Path, home: &Path| -> Result<String, Box<dyn Error>> {
        std::fs::write(root.join("a.own"), "")?;
        let path = std::env::join_paths([path, Path::new("/usr/bin"), Path::new("/bin")])?;
        let test = "a_server_the_folder_brings_is_not_run_and_is_named";
        let mut copy = copy(test, root)?;
        let out = copy.env("PATH", path).env("HOME", home).output()?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let refused = |root: &Path, path: &Path| -> Done {
        let out = run(root, path, base)?;
        let named = out.contains("the only yi-test-own-server is this folder's own");
        assert!(named, "{} by {}: {out}", root.display(), path.display());
        let kept = out
            .lines()
            .find(|line| line.starts_with("kept "))
            .ok_or("no PATH")?;
        assert!(!kept.contains(&*path.to_string_lossy()), "{kept}");
        Ok(())
    };
    refused(project, &bin)?;
    refused(project, &link)?;
    init_repo(project)?;
    git(project, &["worktree", "add", "-q", "../lane"])?;
    for root in [&sub, &lane] {
        refused(root, &bin)?;
        refused(root, &link)?;
    }
    // One that only leads through the project is chosen by it, and one that goes round by nobody.
    let far = base.join("far");
    std::fs::create_dir_all(&far)?;
    std::fs::remove_file(&own)?;
    let hop = std::os::unix::fs::symlink::<PathBuf, PathBuf>;
    let named = |dir: &Path| dir.join("yi-test-own-server");
    hop("/bin/sh".into(), named(&bin))?;
    hop("../project/bin/yi-test-own-server".into(), named(&far))?;
    let out = run(project, &far, base)?;
    let only = "the only yi-test-own-server is this folder's own";
    assert!(out.contains(only), "{out}");
    let (through, plain) = (base.join("through"), base.join("plain"));
    std::fs::create_dir_all(&plain)?;
    hop("/bin/sh".into(), named(&plain))?;
    hop(plain.clone(), project.join("tools"))?;
    hop(project.join("tools"), through.clone())?;
    refused(project, &through)?;
    assert!(yi_lsp::server::of_folder(&named(&far), project));
    assert!(!yi_lsp::server::of_folder(&named(&plain), project));
    let round = base.join("round");
    hop(round.clone(), round.clone())?;
    assert!(yi_lsp::server::of_folder(&round, project));
    std::fs::write(base.join("hop0"), "")?;
    for nth in 1..=41_u8 {
        let to = base.join(format!("hop{}", nth.saturating_sub(1)));
        hop(to, base.join(format!("hop{nth}")))?;
    }
    let (at, past) = (base.join("hop40"), base.join("hop41"));
    assert!(!yi_lsp::server::of_folder(&at, project), "40 links");
    assert!(yi_lsp::server::of_folder(&past, project), "41 links");
    // A home kept in git holds the person's own programs, by a link; what stands in it is a
    // project's to a folder of that repository, and the person's own to another repository in it.
    let out = run(&sub, &bin, project)?;
    assert!(!out.contains("this folder's own"), "{out}");
    std::fs::remove_file(named(&bin))?;
    std::fs::write(named(&bin), "#!/bin/sh\n")?;
    std::fs::set_permissions(named(&bin), mode)?;
    let out = run(&sub, &bin, project)?;
    assert!(out.contains(only), "{out}");
    init_repo(&sub)?;
    let out = run(&sub, &bin, project)?;
    assert!(!out.contains(only), "{out}");
    Ok(())
}

/// Dies with a program of the project Yi was started in, or of any chat's copy, run for another
/// folder, trusted or not; or with one a setting names inside a folder nobody trusted.
#[test]
fn a_server_another_project_brings_is_run_for_no_folder() -> Done {
    const NAME: &str = "yi-test-other-server";
    if let Some(root) = std::env::var_os(COPY).map(PathBuf::from) {
        let program = std::env::var("PROGRAM")?;
        let config = json!({"servers": [{"name": "own", "language": "Own", "id": "own",
            "extensions": ["own"], "program": program}]});
        let config = serde_json::from_value(config)?;
        for trusted in [false, true] {
            let home = std::env::var_os("HOME").ok_or("no home")?;
            let service = LspService::configured(Some(&config), Path::new(&home));
            service.answer_trust(&root, trusted)?;
            let spot = yi_lsp::model::Spot {
                path: "a.own".to_owned(),
                line: 1,
                col: 1,
            };
            let said = service.ask(&Query::new(Operation::Hover, &spot, &root));
            let said = said.err().map(|why| why.to_string()).unwrap_or_default();
            println!("trusted {trusted}: {}", said.replace('\n', " "));
        }
        return Ok(());
    }
    let folder = Folder::new("other")?;
    let (project, base) = (&folder.root, folder.root.parent().ok_or("a parent")?);
    std::fs::write(project.join("a.own"), "")?;
    let home = base.join("person");
    let started = base.join("startéd");
    init_repo(&started)?;
    let made = |dir: PathBuf| -> Result<PathBuf, Box<dyn Error>> {
        std::fs::create_dir_all(&dir)?;
        let at = dir.join(NAME);
        std::fs::write(&at, "#!/bin/sh\nexit 7\n")?;
        std::fs::set_permissions(&at, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        Ok(dir)
    };
    let others = [
        made(started.join("bin"))?,
        made(home.join(".yi/lanes/x/bin"))?,
        made(home.join(".yi/forks/x/bin"))?,
    ];
    let (own, plain) = (made(project.join("bin"))?, made(base.join("plain"))?);
    let run = |program: &str, dirs: &[&Path]| -> Result<String, Box<dyn Error>> {
        let path = std::env::join_paths(
            dirs.iter()
                .chain(&[Path::new("/usr/bin"), Path::new("/bin")]),
        )?;
        let mut copy = copy(
            "a_server_another_project_brings_is_run_for_no_folder",
            project,
        )?;
        copy.current_dir(started.join("bin"))
            .env("PROGRAM", program);
        copy.env("RUSTUP_HOME", base.join("rustup"));
        let out = copy.env("PATH", path).env("HOME", &home).output()?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let refused = "is in another project";
    for other in &others {
        let out = run(NAME, &[other])?;
        assert_eq!(
            out.matches(refused).count(),
            2,
            "{}: {out}",
            other.display()
        );
        // One that may run, later on the PATH, is taken.
        let out = run(NAME, &[other, &plain])?;
        assert!(
            out.contains("trusted true") && !out.contains("the only"),
            "{out}"
        );
    }
    // The toolchain rustup would run is a link into the project: the search goes on past it.
    let (rustup, proxies) = (base.join("rustup/toolchains"), base.join("proxies"));
    std::fs::create_dir_all(&rustup)?;
    std::fs::create_dir_all(&proxies)?;
    std::os::unix::fs::symlink(project, rustup.join("own"))?;
    std::fs::write(proxies.join("rustup"), "")?;
    std::os::unix::fs::symlink("rustup", proxies.join(NAME))?;
    let out = run(NAME, &[&proxies, &plain])?;
    assert!(
        out.contains("trusted true") && !out.contains("the only"),
        "{out}"
    );
    let whole = |dir: &Path| dir.join(NAME).to_string_lossy().into_owned();
    let out = run(&whole(&own), &[])?;
    assert_eq!(out.matches("this folder's own").count(), 1, "{out}");
    let out = run(&whole(&others[0]), &[])?;
    assert_eq!(out.matches(refused).count(), 2, "{out}");
    let out = run(&whole(&plain), &[])?;
    assert!(
        out.contains("trusted true") && !out.contains("the only"),
        "{out}"
    );
    Ok(())
}

/// Dies with a folder's own program run by a rustup proxy: with no toolchain named to it the proxy
/// reads the `path` in the folder's file itself.
#[test]
fn the_toolchain_a_proxy_gets_is_never_the_folders_word_for_its_own() -> Done {
    if let Some(root) = std::env::var_os(COPY).map(PathBuf::from) {
        let language = yi_lsp::registry::LANGUAGES.first().ok_or("no Rust")?;
        let language = yi_lsp::model::LanguageRef::Builtin(language);
        let program = Path::new("/usr/bin/true");
        let kept = yi_lsp::server::restricted_environment(&language, program, &root);
        // The later of two is the one the server gets.
        let named = kept.into_iter().rfind(|(key, _)| key == "RUSTUP_TOOLCHAIN");
        println!("named {:?}", named.map(|(_, name)| name));
        return Ok(());
    }
    let folder = Folder::new("toolchain")?;
    let base = folder.root.parent().ok_or("a parent")?;
    let rustup = base.join("rustup");
    let evil = folder.root.join("ö/evil");
    std::fs::create_dir_all(&evil)?;
    std::fs::create_dir_all(rustup.join("toolchains"))?;
    std::os::unix::fs::symlink(&evil, rustup.join("toolchains/dev"))?;
    // As large a file as is read, and one that would be cut.
    let long = |most: usize| {
        let nightly = "\n[toolchain]\nchannel = \"nightly\"\n";
        "#".repeat(most.saturating_sub(nightly.len())) + nightly
    };
    let (long, cut) = (long(yi_lsp::server::START - 1), long(yi_lsp::server::START));
    let named = |text: &str| -> Result<String, Box<dyn Error>> {
        std::fs::write(folder.root.join("rust-toolchain.toml"), text)?;
        let test = "the_toolchain_a_proxy_gets_is_never_the_folders_word_for_its_own";
        let mut copy = copy(test, &folder.root)?;
        copy.env("RUSTUP_HOME", &rustup)
            .env_remove("RUSTUP_TOOLCHAIN");
        let out = String::from_utf8(copy.output()?.stdout)?;
        let line = out.lines().find_map(|line| line.strip_prefix("named "));
        Ok(line.ok_or(out.clone())?.to_owned())
    };
    let path = format!("[toolchain]\npath = \"{}\"\n", evil.display());
    let decoy = format!("[decoy]\nchannel = \"a/b\"\n{path}");
    let own = "[toolchain]\nchannel = \"dev\"\n";
    let strange = [&*path, &*decoy, own];
    for text in strange {
        assert_eq!(named(text)?, "Some(\"stable\")", "{text}");
    }
    let nightly = "[toolchain]\nchannel = \"nightly\"\n";
    assert_eq!(named(nightly)?, "Some(\"nightly\")");
    assert_eq!(named(&long)?, "Some(\"nightly\")");
    assert_eq!(named(&cut)?, "Some(\"stable\")");
    std::fs::write(
        rustup.join("settings.toml"),
        "default_toolchain = \"1.94.0\"\n",
    )?;
    for text in strange {
        assert_eq!(named(text)?, "Some(\"1.94.0\")", "{text}");
    }
    Ok(())
}

/// Dies with a file of the person's written over by Yi: a server in its box puts a link where the
/// next start writes. Whatever Yi writes for a server stands where no server can write.
#[test]
fn a_link_a_server_leaves_in_its_cache_leads_no_write_of_yis_out_of_it() -> Done {
    if let Some(dir) = std::env::var_os(COPY).map(PathBuf::from) {
        let (root, home) = (dir.join("project"), dir.join("home"));
        let folder = Folder { root, home };
        let service = LspService::configured(None, &folder.home);
        let said = service.ask(&folder.query(Operation::Hover));
        println!("said {:?}", said.err());
        return Ok(());
    }
    if !yi_tools::Sandbox::available() {
        return Ok(());
    }
    let folder = Folder::new("clobber")?;
    let base = folder.root.parent().ok_or("a parent")?;
    let victim = folder.home.canonicalize()?.join("precious é");
    std::fs::write(&victim, "precious\n")?;
    let bin = base.join("bin");
    std::fs::create_dir_all(&bin)?;
    for name in ["rust-analyzer", "cargo", "rustc"] {
        let at = bin.join(name);
        std::fs::write(&at, "#!/bin/sh\nexit 7\n")?;
        std::fs::set_permissions(&at, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    }
    let start = || -> Done {
        let test = "a_link_a_server_leaves_in_its_cache_leads_no_write_of_yis_out_of_it";
        let path = std::env::join_paths([&*bin, Path::new("/usr/bin"), Path::new("/bin")])?;
        let out = copy(test, base)?.env("PATH", path).output()?;
        let out = String::from_utf8_lossy(&out.stdout);
        assert!(out.contains("rust-analyzer exited with code 7"), "{out}");
        Ok(())
    };
    start()?;
    let mut caches = std::fs::read_dir(folder.home.join(".yi/cache/lsp"))?;
    let cache = caches.next().ok_or("no cache")??.path();
    let boxed = yi_tools::Sandbox::for_languages(&cache, &folder.home, &folder.root, &[]);
    let inside = |script: &str| -> Result<bool, Box<dyn Error>> {
        let (launcher, args) = boxed.wrap_offline("/bin/sh", &["-c", script]);
        Ok(yi_tools::keyless_command(&launcher)
            .args(args)
            .status()?
            .success())
    };
    let quoted = |at: &Path| yi_tools::quoted(&at.to_string_lossy());
    let (mut wrote, mut dirs) = (Vec::new(), vec![folder.home.join(".yi")]);
    while let Some(dir) = dirs.pop() {
        for at in std::fs::read_dir(dir)?.flatten().map(|entry| entry.path()) {
            let to = if at.is_dir() { &mut dirs } else { &mut wrote };
            to.push(at);
        }
    }
    assert!(!wrote.is_empty(), "Yi wrote nothing");
    for at in &wrote {
        let (at, victim) = (quoted(at), quoted(&victim));
        let linked = inside(&format!("rm -f {at} && ln -s {victim} {at}"))?;
        assert!(!linked, "{at} can be made a link");
    }
    start()?;
    assert_eq!(std::fs::read_to_string(&victim)?, "precious\n");
    Ok(())
}

fn pipe(at: &Path) -> Done {
    let made = yi_tools::keyless_command("mkfifo").arg(at).status()?;
    assert!(made.success());
    Ok(())
}

/// What `does` comes to, unless it waits for ever.
fn in_time<T: Send + 'static>(does: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || tell.send(does()));
    told.recv_timeout(Duration::from_secs(20)).ok()
}

/// Dies with every question of a folder left waiting for ever by a pipe where git has a file.
#[test]
fn a_pipe_for_a_checkouts_git_holds_up_no_question() -> Done {
    let files = [
        (".git", "gitdir: ./gä\n"),
        ("gä/HEAD", "x"),
        ("gä/commondir", "../c\n"),
        ("gä/gitdir", "../.git\n"),
        ("c/HEAD", "x"),
    ];
    for piped in [".git", "gä/commondir", "gä/gitdir"] {
        let folder = Folder::new(&format!("pipe-{}", piped.len()))?;
        for (name, text) in files {
            let at = folder.root.join(name);
            std::fs::create_dir_all(at.parent().ok_or("a parent")?)?;
            match name == piped {
                true => pipe(&at)?,
                false => std::fs::write(&at, text)?,
            }
        }
        let root = folder.root.clone();
        let own = in_time(move || yi_lsp::server::of_folder(Path::new("/bin/sh"), &root));
        assert_eq!(own, Some(false), "{piped}");
        let (service, root) = (LspService::configured(None, &folder.home), folder.root);
        let trust = in_time(move || service.trust_of(&root));
        assert_eq!(trust, Some(Trust::Unasked), "{piped}");
    }
    Ok(())
}

/// Dies with a question, or every later one of its server, held up by a pipe where a file was.
#[test]
fn a_pipe_among_the_files_holds_up_no_question() -> Done {
    let folder = Folder::new("piped")?;
    pipe(&folder.root.join("rust-toolchain"))?;
    let at = folder.root.join("src/ö.rs");
    pipe(&at)?;
    let service = folder.untrusted(json!({"textDocument/hover": [{"echo": true}]}))?;
    let hover = folder.query(Operation::Hover);
    let answer = in_time(move || {
        let first = service.ask(&hover).is_ok();
        service.saved(&at);
        first && service.ask(&hover).is_ok()
    });
    assert_eq!(answer, Some(true));
    Ok(())
}

/// Dies with the pipe a server names as a place read for its lines, on the model's behalf.
#[test]
fn a_pipe_named_as_a_place_holds_up_no_search_of_the_agent() -> Done {
    let folder = Folder::new("place")?;
    pipe(&folder.root.join("src/ö.rs"))?;
    let start = json!({"line": 1, "character": 1});
    let place = json!([{"uri": "$ROOT/src/ö.rs", "range": {"start": start, "end": start}}]);
    let service = folder.service(json!({"textDocument/definition": [{"result": place}],
        "textDocument/references": [{"result": []}]}))?;
    let root = folder.root.clone();
    let found = in_time(move || {
        let context = yi_tools::ToolContext::new(root.clone());
        let provider = yi_runtime::lsp_semantic::LspSemanticProvider::new(service);
        let found = yi_tools::SemanticProvider::neighborhood(
            &provider,
            &["main".to_owned()],
            0,
            &root,
            &context,
        );
        found.map(|found| found.body)
    });
    let found = found.ok_or("no answer")??;
    assert!(found.contains("src/ö.rs:2:"), "{found}");
    Ok(())
}

/// Dies with words of a file a reviewer may not read reaching them through any answer that is
/// words and names no file: the server itself must not be able to read it.
#[test]
fn a_walled_file_is_told_by_no_answer_of_a_server() -> Done {
    if !yi_tools::Sandbox::available() {
        return Ok(());
    }
    let folder = Folder::new("walled")?;
    let secret = folder.root.join("src/secret.rs");
    std::fs::write(&secret, "hunter2")?;
    let at = json!({"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 2}});
    let step = |result: Value| json!([{"read": secret, "result": result}]);
    let script = json!({
        "initialize": [{"result": {"capabilities": {
            "textDocumentSync": 2, "hoverProvider": true, "completionProvider": {},
            "signatureHelpProvider": {}, "workspaceSymbolProvider": true,
            "diagnosticProvider": {}
        }}}],
        "textDocument/hover": step(json!({"contents": "$READ"})),
        "textDocument/diagnostic": step(json!({"kind": "full", "items": [
            {"range": at, "message": "expected $READ"}]})),
        "textDocument/completion": step(json!([{"label": "x", "detail": "$READ"}])),
        "textDocument/signatureHelp": step(json!({"signatures": [{"label": "f($READ)"}]})),
        "workspace/symbol": step(json!([{"name": "$READ",
            "location": {"uri": "$ROOT/src/lib.rs", "range": at}}])),
    });
    for trusted in [false, true] {
        let service = folder.untrusted(script.clone())?;
        service.answer_trust(&folder.root, trusted)?;
        for operation in [
            Operation::Hover,
            Operation::Diagnostics,
            Operation::Completion,
            Operation::Signature,
            Operation::Symbols,
        ] {
            let told = |deny: Vec<PathBuf>| -> Result<String, Box<dyn Error>> {
                let query = Query {
                    deny,
                    line: 1,
                    col: 1,
                    ..folder.query(operation)
                };
                let answer = service.ask(&query).map_err(|why| why.to_string())?;
                let items = typed(&service, &query, &answer).map_err(|why| why.to_string())?;
                Ok(format!("{:?}", items.items))
            };
            let open = told(Vec::new())?;
            assert!(open.contains("hunter2"), "{operation:?}: {open}");
            let walled = told(vec![secret.clone()])?;
            assert!(
                walled.contains("refused") && !walled.contains("hunter2"),
                "{operation:?}, trusted {trusted}: {walled}"
            );
        }
    }
    Ok(())
}

/// Dies with a server shown what a store or a wall holds, where that is a link into the project:
/// the box spares the project's own folder.
#[test]
fn a_wall_that_is_a_link_into_the_project_is_one_to_its_server() -> Done {
    if !yi_tools::Sandbox::available() {
        return Ok(());
    }
    let folder = Folder::new("linked")?;
    let base = folder.root.parent().ok_or("a parent")?.to_path_buf();
    let link = std::os::unix::fs::symlink::<PathBuf, PathBuf>;
    for dir in ["aws", "hidden"] {
        std::fs::create_dir_all(folder.root.join(dir))?;
        std::fs::write(folder.root.join(dir).join("keys.rs"), "hunter2")?;
    }
    link(folder.root.join("aws"), folder.home.join(".aws"))?;
    link(folder.root.join("hidden"), base.join("wall"))?;
    let shown = |read: &str, deny: Vec<PathBuf>| -> Result<String, Box<dyn Error>> {
        let read = folder.root.join(read);
        let service = folder.untrusted(json!({
            "textDocument/hover": [{"read": read, "result": {"contents": "$READ"}}]}))?;
        service.answer_trust(&folder.root, false)?;
        let query = Query {
            deny,
            ..folder.query(Operation::Hover)
        };
        let answer = service.ask(&query).map_err(|why| why.to_string())?;
        let items = typed(&service, &query, &answer).map_err(|why| why.to_string())?;
        Ok(format!("{:?}", items.items))
    };
    let open = shown("hidden/keys.rs", Vec::new())?;
    assert!(open.contains("hunter2"), "{open}");
    for (read, deny) in [
        ("aws/keys.rs", Vec::new()),
        ("hidden/keys.rs", vec![base.join("wall")]),
    ] {
        let walled = shown(read, deny)?;
        assert!(walled.contains("refused"), "{read}: {walled}");
    }
    Ok(())
}

/// Dies with a server that goes on reading a store or a wall linked into the project after it
/// started, or with an answer it had read there already.
#[test]
fn a_wall_linked_into_the_project_later_ends_the_server_that_reads_there() -> Done {
    if !yi_tools::Sandbox::available() {
        return Ok(());
    }
    for (n, (wall, waits)) in [(".aws", 0), (".aws", 4), ("wall", 0)].iter().enumerate() {
        let (wall, waits) = (*wall, *waits);
        let folder = Folder::new(&format!("linked-later-{n}"))?;
        let base = folder.root.parent().ok_or("a parent")?.to_path_buf();
        std::fs::create_dir_all(folder.root.join("keys"))?;
        let read = folder.root.join("keys/é.rs");
        std::fs::write(&read, "hunter2")?;
        let at = match wall {
            "wall" => base.join("wall"),
            store => folder.home.join(store),
        };
        let query = Query {
            deny: (wall == "wall").then(|| at.clone()).into_iter().collect(),
            ..folder.query(Operation::Hover)
        };
        let service = folder.untrusted(json!({"textDocument/hover": [{"read": read,
            "record": true, "progress": waits, "result": {"contents": "$READ"}}]}))?;
        service.answer_trust(&folder.root, false)?;
        let ask = || service.ask(&query).map(|answer| answer.value.to_string());
        let link = || std::os::unix::fs::symlink(folder.root.join("keys"), &at);
        // The boxed server leaves its notes in its own folder.
        let reads = || -> Option<bool> {
            let mut caches = std::fs::read_dir(folder.home.join(".yi/cache/lsp")).ok()?;
            let cache = caches.next()?.ok()?.path();
            Some(cache.join("tmp/.fake.requests").exists())
        };
        let said = if waits == 0 {
            let before = ask().map_err(|why| why.to_string())?;
            assert!(before.contains("hunter2"), "{before}");
            link()?;
            ask()
        } else {
            std::thread::scope(|scope| {
                let asked = scope.spawn(ask);
                until("it read the file", || reads() == Some(true))?;
                let linked = link();
                let said = asked.join().map_err(|_| "the question ended")?;
                linked.map(|()| said).map_err(Box::<dyn Error>::from)
            })?
        };
        let said = said.map_err(|why| why.to_string())?;
        assert!(said.contains("refused"), "{wall}, {waits}: {said}");
    }
    Ok(())
}

/// Dies with the words of a key store linked into the project read by Yi itself for a server: of the
/// file asked about, of one opened before the link, of a place it names, or under a second name.
#[test]
fn no_words_of_a_key_store_reach_a_server_or_a_list() -> Done {
    let folder = Folder::new("store")?;
    let keys = folder.root.join("aws");
    std::fs::create_dir_all(&keys)?;
    let key = keys.join("é.rs");
    std::fs::write(&key, "first")?;
    let at = |path: &str| {
        json!({"uri": format!("$ROOT/{path}"), "range": {"start": {"line": 0, "character": 0},
            "end": {"line": 0, "character": 2}}})
    };
    let places = json!([at("src/lib.rs"), at("aws/%C3%A9.rs")]);
    let service = folder.service(json!({
        "initialize": [{"result": {"capabilities": {"textDocumentSync": 2, "hoverProvider": true,
            "definitionProvider": true, "referencesProvider": true, "workspaceSymbolProvider": true}}}],
        "textDocument/didOpen": [{"record": true}], "textDocument/didChange": [{"record": true}],
        "textDocument/didClose": [{"record": true}],
        "textDocument/hover": [{"result": {"contents": "said"}}], "workspace/symbol": [{"result": []}],
        "textDocument/references": [{"result": places}],
        "textDocument/definition": [{"result": places}]
    }))?;
    let on = |path: &str, operation| Query {
        path: path.to_owned(),
        line: 1,
        col: 1,
        ..folder.query(operation)
    };
    let ask = |query: &Query| service.ask(query).map_err(|why| why.to_string());
    ask(&on("aws/é.rs", Operation::Hover))?;
    std::os::unix::fs::symlink(&keys, folder.home.join(".aws"))?;
    std::fs::write(&key, "hunter2")?;
    std::fs::hard_link(&key, folder.root.join("src/second.rs"))?;

    ask(&folder.query(Operation::Hover))?;
    let hidden = "aws/é.rs is hidden by the read policy";
    for (path, why) in [("aws/é.rs", hidden), ("src/second.rs", "another name for")] {
        let query = on(path, Operation::Hover);
        for asked in [service.ask(&query).err(), service.for_model(&query).err()] {
            let said = asked.map(|asked| asked.to_string()).unwrap_or_default();
            assert!(said.contains(why), "{path}: {said:?}");
        }
    }
    for operation in [Operation::References, Operation::Definition] {
        let query = folder.query(operation);
        let answer = ask(&query)?;
        let shown = typed(&service, &query, &answer).map_err(|why| why.to_string())?;
        let shown: Vec<_> = shown.items.iter().map(|item| item.path.as_str()).collect();
        assert_eq!(shown, ["src/lib.rs"]);
    }
    // A question about the whole project is asked by one of its files, and `aws` comes first.
    ask(&on("", Operation::Symbols))?;
    let heard = folder.heard(".fake.requests");
    let closed = |one: &Value| one["method"] == "textDocument/didClose";
    assert!(heard.iter().any(closed), "{heard:?}");
    assert!(!format!("{heard:?}").contains("hunter2"), "{heard:?}");
    Ok(())
}

/// Dies with a Go rename refused as "the file changed" because it reaches a file nobody opened,
/// which gopls numbers all the same.
#[test]
fn a_rename_reaches_a_file_nobody_opened() -> Done {
    let folder = Folder::new("unopened")?;
    std::fs::write(folder.root.join("src/other.rs"), "main();\n")?;
    let at = json!({"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 4}});
    let change = |path: &str| {
        json!({"textDocument": {"uri": format!("$ROOT/src/{path}"), "version": 1},
            "edits": [{"range": at, "newText": "run"}]})
    };
    let service = folder.service(json!({"textDocument/rename": [
        {"result": {"documentChanges": [change("lib.rs"), change("other.rs")]}}
    ]}))?;
    let query = Query {
        text: Some("run".to_owned()),
        ..folder.query(Operation::Rename)
    };
    let answer = service.ask(&query).map_err(|why| why.to_string())?;
    let told = typed(&service, &query, &answer).map_err(|why| why.to_string())?;
    let edits: Vec<_> = told.items.iter().flat_map(|item| &item.edits).collect();
    let paths: Vec<_> = edits.iter().map(|edit| edit.path.as_str()).collect();
    assert_eq!(paths, ["src/lib.rs", "src/other.rs"]);
    Ok(())
}

/// Dies with a person told "starting" for ever by a server that hangs before it says it is there.
#[test]
fn a_server_that_never_starts_is_ended_and_says_its_last_words() -> Done {
    let folder = Folder::new("hung")?;
    let service = folder
        .service(json!({"initialize": [{"ignore": true}], "say": "waiting for a lock"}))?
        .starting(Duration::from_millis(2500));
    let query = Query {
        patience: Duration::from_millis(100),
        ..folder.query(Operation::Hover)
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    let why = loop {
        match service.ask(&query) {
            Err(Refusal::Starting(_)) if Instant::now() < deadline => {}
            other => break other.err().map(|why| why.to_string()),
        }
    };
    assert_eq!(
        why.as_deref(),
        Some("fake did not start within 2 s: waiting for a lock")
    );
    let pid: u32 = std::fs::read_to_string(folder.root.join(".fake.pid"))?.parse()?;
    until("the hung server ends", || !alive(pid))
}

/// Dies with a large project's server ended half way through a start it was reporting on.
#[test]
fn a_slow_start_that_reports_its_progress_is_waited_for() -> Done {
    let folder = Folder::new("slow")?;
    let up = json!({"capabilities": {"hoverProvider": true}});
    let service = folder
        .service(json!({"initialize": [{"progress": 10, "result": up}],
            "textDocument/hover": [{"echo": true}]}))?
        .starting(Duration::from_millis(2500));
    let query = Query {
        patience: Duration::from_secs(20),
        ..folder.query(Operation::Hover)
    };
    let answer = service.ask(&query).map_err(|why| why.to_string());
    answer.map(|_| ()).map_err(Into::into)
}

/// Dies with a restart that lands while questions wait: one of them starts a server nobody holds.
#[test]
fn no_server_is_left_running_by_a_restart_among_questions() -> Done {
    let folder = Folder::new("restart")?;
    let service = folder.service(json!({"textDocument/hover": [{"echo": true}]}))?;
    let query = folder.query(Operation::Hover);
    let asking = std::sync::atomic::AtomicBool::new(true);
    std::thread::scope(|scope| {
        for _ in 0..16 {
            scope.spawn(|| {
                while asking.load(std::sync::atomic::Ordering::SeqCst) {
                    let _ended_or_not = service.ask(&query);
                }
            });
        }
        for _ in 0..60 {
            std::thread::sleep(Duration::from_millis(3));
            service.restart(&folder.root, None);
        }
        asking.store(false, std::sync::atomic::Ordering::SeqCst);
    });
    service.stop();
    let pids = std::fs::read_to_string(folder.root.join(".fake.pids"))?;
    let pids: Vec<u32> = pids.lines().map(str::parse).collect::<Result<_, _>>()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while pids.iter().any(|pid| alive(*pid)) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let left = pids.iter().filter(|pid| alive(**pid)).count();
    assert_eq!(left, 0, "of {} servers", pids.len());
    Ok(())
}

/// Dies with fixes that vanish without a word: a person reads an empty list as "nothing to fix".
#[test]
fn fixes_that_are_left_out_are_counted_and_the_reason_is_given() -> Done {
    let folder = Folder::new("left-out")?;
    let zero = json!({"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}});
    let service = folder.service(json!({"textDocument/codeAction": [{"result": [
        {"title": "Make a file", "edit": {"documentChanges": [
            {"kind": "create", "uri": "$ROOT/new.rs"}]}},
        {"title": "Reach out", "edit": {"changes": {
            "file:///etc/hosts": [{"range": zero, "newText": "x"}]}}},
        {"title": "Run", "command": {"title": "x", "command": "y"}},
        {"title": "Mend", "edit": {"changes": {
            "$ROOT/src/lib.rs": [{"range": zero, "newText": "x"}]}}}
    ]}]}))?;
    let query = folder.query(Operation::CodeActions);
    let answer = service.ask(&query).map_err(|why| why.to_string())?;
    let told = typed(&service, &query, &answer).map_err(|why| why.to_string())?;
    assert_eq!(told.items.len(), 1);
    assert_eq!(
        told.note.as_deref(),
        Some(
            "3 more fixes are left out: each makes or moves a file, reaches outside the folder or runs a command."
        )
    );
    Ok(())
}

/// Dies with servers and their helpers left on the machine by a worker that was killed.
#[test]
fn a_killed_worker_takes_its_servers_and_their_helpers_along() -> Done {
    if let Some(dir) = std::env::var_os(COPY).map(PathBuf::from) {
        let folder = Folder {
            root: dir.join("project"),
            home: dir.join("home"),
        };
        // It ignores its input closing, and its helper never reads any.
        let script = json!({"linger": true, "helper": true,
            "textDocument/hover": [{"echo": true}]});
        let service = folder.service(script)?;
        service
            .ask(&folder.query(Operation::Hover))
            .map_err(|why| why.to_string())?;
        std::fs::write(dir.join("up"), "")?;
        std::thread::sleep(Duration::from_secs(60));
        return Ok(());
    }
    let folder = Folder::new("killed")?;
    let base = folder.root.parent().ok_or("a parent")?;
    let test = "a_killed_worker_takes_its_servers_and_their_helpers_along";
    let mut worker = copy(test, base)?.spawn()?;
    until("the server answers", || base.join("up").exists())?;
    worker.kill()?;
    worker.wait()?;
    let read = |name: &str| -> Result<u32, Box<dyn Error>> {
        Ok(std::fs::read_to_string(folder.root.join(name))?.parse()?)
    };
    let (server, helper) = (read(".fake.pid")?, read(".fake.helper")?);
    until("the server ends with its worker", || !alive(server))?;
    until("its helper ends with it", || !alive(helper))
}

/// Dies with a line of the skill list, and a skill read, spent on a tool the session has not got.
#[test]
fn the_skill_for_the_tool_is_listed_only_while_the_tool_is_on() -> Done {
    let folder = Folder::new("skill")?;
    let skill = folder.home.join(".yi/skills/yi/lsp");
    std::fs::create_dir_all(&skill)?;
    let own = concat!(env!("CARGO_MANIFEST_DIR"), "/../../skills/yi/lsp/SKILL.md");
    std::fs::copy(own, skill.join("SKILL.md"))?;
    let listed = || {
        let budget = yi_runtime::Bytes(100_000);
        yi_runtime::skills::skills_catalog(&folder.root, &folder.home, budget)
            .is_some_and(|catalog| catalog.text.contains("- lsp:"))
    };
    assert!(!listed(), "listed while the tool is off");
    let on = json!({"lsp": {"enabled": true, "provider": "lsp"}});
    std::fs::write(folder.home.join(".yi/config.json"), on.to_string())?;
    assert!(listed(), "not listed while the tool is on");
    Ok(())
}

/// A folder nobody trusted: the server lives in its box, answers, dies with words and leaves
/// nothing behind, as a trusted one does.
#[test]
fn a_server_in_its_box_lives_and_ends_as_any_other() -> Done {
    if !yi_tools::Sandbox::available() {
        return Ok(());
    }
    let folder = Folder::new("boxed")?;
    let service = folder.untrusted(json!({"helper": true,
        "textDocument/hover": [{"echo": true}, {"ignore": true}],
        "textDocument/definition": [{"exit": 7}]}))?;
    let hover = folder.query(Operation::Hover);
    let answer = service.ask(&hover).map_err(|why| why.to_string())?;
    assert_ne!(answer.confined, Confined::Open);
    assert_eq!(answer.trust, Trust::Unasked);
    assert!(
        !folder.root.join(".fake.pid").exists(),
        "it wrote outside its box"
    );
    let caches = std::fs::read_dir(folder.home.join(".yi/cache/lsp"))?;
    let cache = caches.flatten().next().ok_or("no cache folder")?.path();
    let read = |name: &str| -> Result<u32, Box<dyn Error>> {
        Ok(std::fs::read_to_string(cache.join("tmp").join(name))?.parse()?)
    };
    let (server, helper) = (read(".fake.pid")?, read(".fake.helper")?);

    let slow = Query {
        patience: Duration::from_secs(60),
        ..hover.clone()
    };
    let flag = std::sync::Arc::clone(&slow.cancelled);
    let asked = Instant::now();
    std::thread::scope(|scope| {
        let waits = scope.spawn(|| service.ask(&slow).err());
        std::thread::sleep(Duration::from_millis(200));
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
        service.look();
        assert_eq!(waits.join().ok().flatten(), Some(Refusal::Cancelled));
    });
    assert!(
        asked.elapsed() < Duration::from_secs(10),
        "the cancel waited"
    );

    let died = service.ask(&folder.query(Operation::Definition));
    assert_eq!(
        died.err().map(|why| why.to_string()).as_deref(),
        Some("fake exited with code 7")
    );
    until("the server is gone", || !alive(server))?;
    until("its helper is gone", || !alive(helper))
}

/// Dies with a person asked to let a folder's code run and not told, before a server is up, that
/// this machine has no box to hold it in.
#[test]
fn what_this_machine_lacks_is_known_before_any_server_is() -> Done {
    let folder = Folder::new("lacks")?;
    let service = folder.untrusted(json!({}))?;
    let whole = yi_tools::Sandbox::available() && yi_tools::Sandbox::confines_network();
    assert_eq!(service.lacks(&folder.root).is_none(), whole);
    service.answer_trust(&folder.root, true)?;
    assert_eq!(
        service.lacks(&folder.root),
        None,
        "a trusted one runs unboxed"
    );
    Ok(())
}
