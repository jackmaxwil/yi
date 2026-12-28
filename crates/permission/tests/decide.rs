#![allow(dead_code)]

use std::error::Error;
use std::path::PathBuf;

use yi_permission::{
    CatastrophicContext, ConfigRule, ConfigRuleAction, Decision, PermissionMode, SessionRules,
    ToolCall, canonical_command_identity, canonical_tool_identity, command_reads_above_store,
    command_reads_alias, command_reads_credentials, decide, git_dirs, grants, is_catastrophic,
    lexical_normalize,
};
use yi_types::permission::{RuleDecision, RuleKind, SessionPermissionState};

use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

fn context() -> CatastrophicContext {
    CatastrophicContext {
        home_dir: Some(PathBuf::from("/home/user")),
        working_dir: Some(PathBuf::from("/home/user/project")),
        workspace_git: vec![PathBuf::from("/home/user/project/.git")],
        host_owned: vec![PathBuf::from("/home/user/.yi/sessions")],
    }
}

fn bash_call<'a>(command: &'a str, canonical: &'a str) -> ToolCall<'a> {
    ToolCall {
        tool_name: "bash",
        reads_only: false,
        irreversible: true,
        in_workspace: false,
        rule_kind: RuleKind::Command,
        canonical,
        display: command,
        targets: &[],
        command: Some(command),
    }
}

fn read_call<'a>(targets: &'a [PathBuf]) -> ToolCall<'a> {
    ToolCall {
        tool_name: "read",
        reads_only: true,
        irreversible: false,
        in_workspace: true,
        rule_kind: RuleKind::StructuredTool,
        canonical: "read-canonical",
        display: "read file",
        targets,
        command: None,
    }
}

#[test]
fn lexical_normalizer_pops_dotdot_without_touching_the_filesystem() -> TestResult {
    assert_eq!(
        lexical_normalize(&PathBuf::from("/home/user/../..")),
        PathBuf::from("/")
    );
    assert_eq!(
        lexical_normalize(&PathBuf::from("/a/./b/../c")),
        PathBuf::from("/a/c")
    );
    Ok(())
}

#[test]
fn catastrophic_paths_cover_system_home_credentials_and_workspace_git() -> TestResult {
    let context = context();
    for path in [
        "/",
        "/etc",
        "/etc/passwd",
        "/usr/bin/thing",
        "/home/user",
        "/home/user/.ssh/id_rsa",
        "/home/user/.config",
        "/home/user/project/.git",
        "/home/user/project/.git/HEAD",
    ] {
        assert!(is_catastrophic(&PathBuf::from(path), &context), "{path}");
    }
    for path in [
        "/home/user/project/src/main.rs",
        "/home/user/.config/app/settings.json",
        "/home/user/notes.txt",
    ] {
        assert!(!is_catastrophic(&PathBuf::from(path), &context), "{path}");
    }
    Ok(())
}

#[test]
fn sed_expressions_are_not_credential_paths_but_script_files_are() {
    assert_eq!(
        command_reads_credentials(
            "sed -i -e 's,/home/user/.ssh,public,g' README.md",
            &context()
        ),
        None
    );
    assert_eq!(
        command_reads_credentials("sed -i / README.md", &context()),
        None
    );
    assert!(command_reads_credentials("sed -f ~/.netrc README.md", &context()).is_some());
}

/// `context` with a home no automounter serves: macOS mounts `/home`, so each stat there waits.
fn noclip_context() -> CatastrophicContext {
    let home = PathBuf::from("/nonexistent/user");
    CatastrophicContext {
        working_dir: Some(home.join("project")),
        workspace_git: vec![home.join("project/.git")],
        host_owned: vec![home.join(".yi/sessions")],
        home_dir: Some(home),
    }
}

fn noclip(command: &str) -> Decision {
    let session = SessionRules::new();
    let call = bash_call(command, command);
    decide(
        &call,
        PermissionMode::NoClip,
        &[],
        &session,
        &[],
        &noclip_context(),
    )
}

/// Dies with noclip letting a common delete or move of home, a parent or a kept folder through:
/// nothing but this answer stands between the command and the files.
#[test]
fn noclip_refuses_the_common_ways_to_delete_home() {
    for command in [
        "rm -rf ~",
        "rm -rf ~/",
        "rm -rf ~/*",
        "rm -rf ~/.*",
        "rm -rf ~/{*,.*}",
        "rm -rf ~/[a-z]*",
        "rm -rf ~user",
        "rm -rf $HOME",
        "rm -rf \"$HOME\"",
        "rm -rf \"$HOME\"/*",
        "rm -rf \"${HOME:?}\"/*",
        "rm -rf ${HOME}/",
        "rm -rf /nonexistent/user",
        "rm -rf /nonexistent/user/",
        "rm -rf '/nonexistent/user'/*",
        "rm -rf /nonexistent/user/project/..",
        "rm -rf ../../user",
        "rm -rf /nonexistent",
        "rm -rf ~/Documents",
        "\\rm -rf ~",
        "/bin/rm -rf ~",
        "sudo rm -rf ~",
        "true; rm -rf ~",
        "cd ~ && rm -rf *",
        "cd ~ && rm -rf .",
        "cd && rm -rf ./*",
        "cd \"$HOME\" && find . -delete",
        "cd .. && cd .. && rm -rf ./user",
        "find ~ -delete",
        "find ~/ -mindepth 1 -delete",
        "find / -name '*' -delete",
        "find $HOME -exec rm -rf {} +",
        "find ~ -print0 | xargs -0 rm -rf",
        "sh -c 'rm -rf ~'",
        "bash -c \"cd ~; rm -rf *\"",
        "D=~; rm -rf $D",
        "nohup rm -rf ~ &",
        "python3 -c \"import shutil; shutil.rmtree('/nonexistent/user')\"",
        "rm -rf /",
        "rm -rf /*",
        "mv ~ /tmp/away",
        "mv \"$HOME\" /tmp/away",
        "mv ~/* /tmp/away/",
        "mv /nonexistent /tmp/away",
        "sudo mv -t /tmp/away ~",
        "cd ~ && mv * /tmp/away",
        "python3 -c \"import shutil; shutil.move('/nonexistent/user', '/tmp/x')\"",
        "rm -rf /nonexistent/$USER",
        "rm -rf \"/nonexistent/${USER}\"/*",
        "rm -rf /nonexistent/$LOGNAME",
        "rm -rf /nonexistent/$(whoami)",
        "rm -rf /nonexistent/$(id -un)",
        "rm -rf \"${HOME:?HOME is unset}\"",
        "rm -rf ${HOME%/}",
        "bash -c 'cd; rm -rf *'",
        "{ cd; rm -rf *; }",
        "cd 2>/dev/null; rm -rf *",
        "cd >/dev/null && rm -rf *",
        "python3 -c \"import os, shutil; shutil.rmtree(os.getenv('HOME'))\"",
        "python3 -c \"import os, shutil; shutil.rmtree(os.environ.get('HOME'))\"",
        "node -e \"fs.rmSync(os.homedir(), {recursive: true})\"",
        "node -e \"fs.rmdirSync('/nonexistent/user')\"",
        "ruby -e \"FileUtils.rm_rf('/nonexistent/user')\"",
        "npx rimraf ~",
        "mv ~{,.bak}",
        "mv \\\n  ~ /tmp/away",
        "mv ~/Desktop /tmp/away 2>/dev/null",
        "rm -rf ~/.[a-z]*",
        "rm -rf ~/D*",
        "rm -rf ~/{Documents,Desktop}",
        "rm -rf ~/Documents/*",
        "rm -rf /nonexistent/*",
        "rm -rf build ~ 2>&1",
        "rm -rf $(echo ~)",
        "for d in ~/*; do rm -rf \"$d\"; done",
    ] {
        let decision = noclip(command);
        assert!(
            matches!(&decision, Decision::Deny { reason, .. } if reason.contains("home folder")),
            "{command}: {decision:?}"
        );
    }
}

/// Dies with a cell refused for a home or a slash it only mentions, or one deleting either allowed.
#[test]
fn a_cell_is_refused_only_for_what_its_delete_names() {
    let judged = |code| yi_permission::cell_destroys_home(code, &noclip_context());
    for code in [
        "name = url.split(\"/\")[-1]\nshutil.rmtree(tmp)",
        "mid = n // 2\nshutil.rmtree('build')",
        "share = done / total; shutil.rmtree(root / 'build')",
        "path = name.replace('/', '_')\nos.rename(path, 'x')",
        "home = Path.home()\nshutil.rmtree(home / \"project\" / \"target\")",
        "sizes = [\"/\", Path.home()]\nall = {**sizes}\nshutil.rmtree(\"build\")",
        "print(os.path.expanduser('~'))\nsubprocess.run([\"rm\", \"-rf\", \"build\"])",
    ] {
        assert_eq!(judged(code), None, "{code}");
    }
    for code in [
        "shutil.rmtree(\"/\")",
        "shutil.rmtree('/', ignore_errors=True)",
        "subprocess.run([\"rm\", \"-rf\", \"/\"])",
        "os.system('rm -rf /')",
        "os.system('rm -rf / --no-preserve-root')",
        "shutil.move(\"/\", \"/mnt\")",
        "shutil.rmtree(Path.home() / \"Documents\")",
        "shutil.rmtree(str(Path.home()))",
        "home = Path.home()\nshutil.rmtree(home)",
        "home = os.path.expanduser('~')\nshutil.rmtree(\n    home,\n)",
        "home = Path.home()\nshutil.rmtree(home / \"Documents\")",
    ] {
        assert!(judged(code).is_some(), "{code}");
    }
}

/// Dies with noclip refusing everyday deletes under home, or asking about or containing a call.
#[test]
fn noclip_runs_ordinary_commands_unasked() {
    for command in [
        "rm -rf target",
        "rm -rf ./*.log",
        "rm -rf ~/project/target",
        "find ~/project/target -name '*.o' -delete",
        "cd ~/project && rm -rf build",
        "rm -rf ~/{notes,drafts}.bak",
        "rm -rf ~/project/{target,dist}",
        "rm -rf ~/Downloads/*.dmg",
        "cd .. && ls",
        "cd .. && make",
        "cd ~ && git status",
        "cp notes.md ~",
        "mv notes.md ~",
        "mv notes.md ~ 2>&1",
        "mv a .. 2>&1",
        "mv report.pdf ~/Desktop 2>/dev/null",
        "cp init.lua ~/.config/",
        "[ -d ~/.config ] || mkdir ~/.config",
        "[ -f a.log ] && rm a.log",
        "grep -r TODO ~",
        "node -e 'fs.rmSync(\"dist\", {recursive: true}) // tidy'",
        "cat > Dockerfile <<EOF\nCOPY . /\nRUN rm -rf /tmp/x\nEOF",
        "ls ~",
        "ls -la ~ | head",
        "find ~ -name notes.md",
        "mv notes.md ~/Documents/",
        "mv -t ~/Documents notes.md",
        "mv ~/project/a.txt /tmp/",
        "docker run --rm -v ~/project:/work alpine",
        "curl https://example.com",
        "git push origin main",
    ] {
        let decision = noclip(command);
        assert!(
            matches!(decision, Decision::Allow { .. }),
            "{command}: {decision:?}"
        );
    }
    let at_home = CatastrophicContext {
        working_dir: noclip_context().home_dir,
        ..noclip_context()
    };
    for command in [
        "[ -f a.log ] && rm a.log",
        "rm -rf project/target",
        "rm -f *.log",
        "cat > clean.sh <<EOF\n/* tidy */\nrm -rf build\nEOF",
    ] {
        let hit = yi_permission::command_destroys_home(command, &at_home);
        assert_eq!(hit, None, "{command}, with home as the folder");
    }
}

/// Dies with noclip dropping a guard it promises beside home: a key, the undo store, a deny rule.
#[test]
fn noclip_keeps_keys_protected_paths_and_deny_rules() -> TestResult {
    for command in [
        "cat ~/.ssh/id_rsa",
        "cat ~/.yi/providers/tokens/openrouter.json",
        "cat ~/.yi/oauth/work.json",
        "cat ~/.yi/mcp.json",
        "rm -rf ~/.ssh",
        "rm -rf /nonexistent/user/project/.git",
        "rm -rf /usr/lib",
    ] {
        let decision = noclip(command);
        assert!(
            matches!(decision, Decision::Deny { .. }),
            "{command}: {decision:?}"
        );
    }
    let session = SessionRules::new();
    let rules = [ConfigRule::new(
        "bash",
        "cargo publish*",
        ConfigRuleAction::Deny,
    )?];
    let key = [PathBuf::from("/nonexistent/user/.aws/credentials")];
    for (call, rules) in [
        (bash_call("cargo publish", "c"), rules.as_slice()),
        (read_call(&key), &[]),
    ] {
        let decision = decide(
            &call,
            PermissionMode::NoClip,
            rules,
            &session,
            &[],
            &noclip_context(),
        );
        assert!(
            matches!(decision, Decision::Deny { .. }),
            "{}: {decision:?}",
            call.display
        );
    }
    Ok(())
}

#[test]
fn configured_deny_beats_session_allow() -> TestResult {
    let context = context();
    let mut session = SessionRules::new();
    let canonical = canonical_command_identity("cargo publish", "/home/user/project");
    session.insert(
        RuleKind::Command,
        &canonical,
        "cargo publish",
        RuleDecision::Allow,
    )?;
    let config = vec![
        ConfigRule::new("bash", "*publish*", ConfigRuleAction::Deny).map_err(|e| e.to_string())?,
    ];

    let call = bash_call("cargo publish", &canonical);
    let decision = decide(
        &call,
        PermissionMode::Yolo,
        &config,
        &session,
        &[],
        &context,
    );
    assert!(matches!(decision, Decision::Deny { .. }), "{decision:?}");
    Ok(())
}

#[test]
fn session_allow_rule_admits_the_exact_call() -> TestResult {
    let context = context();
    let mut session = SessionRules::new();
    let canonical = canonical_command_identity("cargo build", "/home/user/project");
    session.insert(
        RuleKind::Command,
        &canonical,
        "cargo build",
        RuleDecision::Allow,
    )?;

    let call = bash_call("cargo build", &canonical);
    let allowed = decide(&call, PermissionMode::Ask, &[], &session, &[], &context);
    assert_eq!(
        allowed,
        Decision::Allow {
            reason: "allowed by session rule".to_owned()
        }
    );

    let other_canonical = canonical_command_identity("cargo test", "/home/user/project");
    let other = bash_call("cargo test", &other_canonical);
    assert!(matches!(
        decide(&other, PermissionMode::Ask, &[], &session, &[], &context),
        Decision::Ask { .. }
    ));
    Ok(())
}

#[test]
fn mode_fallbacks_match_the_reference_gate() -> TestResult {
    let context = context();
    let session = SessionRules::new();
    let targets = vec![PathBuf::from("/home/user/project/src/main.rs")];
    let read = read_call(&targets);
    assert_eq!(
        decide(&read, PermissionMode::Ask, &[], &session, &[], &context),
        Decision::Allow {
            reason: "read-only invocation allowed".to_owned()
        }
    );
    let write = bash_call("cargo build", "c4");
    assert!(matches!(
        decide(&write, PermissionMode::Ask, &[], &session, &[], &context),
        Decision::Ask { .. }
    ));
    assert_eq!(
        decide(&write, PermissionMode::Yolo, &[], &session, &[], &context),
        Decision::Allow {
            reason: "allowed by yolo mode".to_owned()
        }
    );
    Ok(())
}

#[test]
fn session_state_round_trips_and_rejects_tampering() -> TestResult {
    let mut session = SessionRules::new();
    let canonical = canonical_command_identity("just check", "/home/user/project");
    session.insert(
        RuleKind::Command,
        &canonical,
        "just check",
        RuleDecision::Allow,
    )?;
    let state = session.state().clone();

    let reloaded = SessionRules::load(state.clone())?;
    assert_eq!(
        reloaded.decision_for(RuleKind::Command, &canonical),
        Some(RuleDecision::Allow)
    );

    let mut tampered = state;
    if let Some(rule) = tampered.rules.first_mut() {
        rule.generation = 0;
    }
    assert!(SessionRules::load(tampered).is_err());

    let bad_version = SessionPermissionState {
        version: 1,
        ..SessionPermissionState::default()
    };
    assert!(SessionRules::load(bad_version).is_err());
    Ok(())
}

fn auto(call: &ToolCall<'_>) -> Decision {
    decide(
        call,
        PermissionMode::Auto,
        &[],
        &SessionRules::new(),
        &[],
        &context(),
    )
}

fn write_call<'a>(targets: &'a [PathBuf], in_workspace: bool) -> ToolCall<'a> {
    ToolCall {
        tool_name: "write",
        reads_only: false,
        irreversible: true,
        in_workspace,
        rule_kind: RuleKind::StructuredTool,
        canonical: "write-canonical",
        display: "write file",
        targets,
        command: None,
    }
}

/// #911 review: allowed bash read the new stores by a glob, a parent directory, a link or
/// letter case, since the belt compared spellings and only paths beneath a store.
#[test]
fn a_credential_read_is_named_by_glob_parent_link_and_case() -> TestResult {
    let lexical = context();
    for command in [
        "cat ~/.n?trc",
        "cat ~/.config/*/hosts.yml",
        "cat ~/.{netrc,npmrc}",
        "cat '~/.yi/oauth/acme.json'",
        "cat /home/*/.netrc",
        "cat ~/{.netrc,x}",
        "cat ~/[.]netrc",
        "cat \"$HOME\"/.npmrc",
        "cat /home/user/\\.netrc",
    ] {
        assert!(
            command_reads_credentials(command, &lexical).is_some(),
            "{command}"
        );
    }
    for command in [
        "grep -r oauth_token ~/.config",
        "rg token ~",
        "grep -r oauth_token /",
        "find /home -name .npmrc",
    ] {
        assert!(
            command_reads_credentials(command, &lexical).is_none(),
            "{command}: an ancestor directory is not a store read"
        );
        assert!(
            command_reads_above_store(command, &lexical).is_some(),
            "{command}: the walk over a store parent must stay contained"
        );
        let call = bash_call(command, "canonical");
        assert!(
            matches!(
                decide(
                    &call,
                    PermissionMode::Auto,
                    &[],
                    &SessionRules::new(),
                    &[],
                    &lexical
                ),
                Decision::Contain { .. }
            ),
            "{command} must stay contained in auto"
        );
    }
    // A plain glob never matches a dotfile, and a sibling of a store is not one.
    for command in [
        "ls ~/*.md",
        "cat ~/notes/*.txt",
        "ls ~/.config/nvim",
        "cat ~/.cargo/config.toml",
    ] {
        assert!(
            command_reads_credentials(command, &lexical).is_none(),
            "{command}"
        );
    }

    let root = Scratch::new("yi-belt-identity")?;
    let home = root.join("home");
    std::fs::create_dir_all(home.join(".config/gh"))?;
    std::fs::write(home.join(".netrc"), "machine x password y")?;
    std::os::unix::fs::symlink(home.join(".config"), root.join("cfg"))?;
    let real = CatastrophicContext {
        home_dir: Some(home.clone()),
        working_dir: Some(root.to_path_buf()),
        workspace_git: Vec::new(),
        host_owned: vec![home.join(".yi/sessions")],
    };
    let commands = vec![
        // `cfg` is `~/.config`, so the kernel opens `~/.netrc`; popped first, it is `<root>/.netrc`.
        "cat cfg/../.netrc".to_owned(),
        "cat cfg/gh/hosts.yml".to_owned(),
        "cat cfg/*/hosts.yml".to_owned(),
    ];
    for command in commands {
        assert!(
            command_reads_credentials(&command, &real).is_some(),
            "{command}"
        );
    }
    assert!(
        command_reads_credentials("grep -r token cfg", &real).is_none(),
        "a walk over the ancestor stays off the store-read list"
    );
    assert!(
        command_reads_above_store("grep -r token cfg", &real).is_some(),
        "a walk over the ancestor stays contained"
    );
    // Another letter case names the same file only where the filesystem folds case (macOS).
    if home.join(".NETRC").exists() {
        let command = format!("cat {}/.NETRC", home.display());
        assert!(
            command_reads_credentials(&command, &real).is_some(),
            "{command}"
        );
    }
    Ok(())
}

/// A store linked to a file in another store names that file once, so a link outside both
/// still asks; a store linked to a dotfiles copy with one name asks nothing.
#[test]
fn a_store_linked_into_another_store_counts_its_name_once() -> TestResult {
    let (scratch, context) = crate::open::keyed("yi-belt-store-link")?;
    let home = scratch.join("home");
    std::fs::create_dir_all(home.join(".aws"))?;
    std::fs::create_dir_all(scratch.join("dotfiles"))?;
    std::fs::write(home.join(".aws/netrc"), "machine x password y")?;
    std::fs::write(scratch.join("dotfiles/npmrc"), "//registry:_authToken=x")?;
    std::os::unix::fs::symlink(home.join(".aws/netrc"), home.join(".netrc"))?;
    std::os::unix::fs::symlink(scratch.join("dotfiles/npmrc"), home.join(".npmrc"))?;
    std::fs::hard_link(
        home.join(".aws/netrc"),
        scratch.join("workspace/netrc-copy"),
    )?;
    let asked = command_reads_alias("ls", &context).unwrap_or_default();
    assert!(asked.contains("hard link outside the stores"), "{asked:?}");
    std::fs::remove_file(scratch.join("workspace/netrc-copy"))?;
    assert_eq!(command_reads_alias("ls", &context), None);
    Ok(())
}

/// Each distinct `cd` target is one more place a path is judged from, so past the cap the
/// command asks and says why; a target named twice counts once.
#[test]
fn cd_targets_are_capped_loudly_and_counted_once() -> TestResult {
    let (_scratch, context) = crate::open::keyed("yi-belt-cd-cap")?;
    let cds = |n: usize| (0..n).map(|i| format!("cd /d{i}; ")).collect::<String>() + "ls";
    assert_eq!(command_reads_alias(&cds(63), &context), None);
    let past = command_reads_alias(&cds(64), &context).unwrap_or_default();
    assert!(
        past.contains("past the check's cap of 64 (CD_DIRS_MAX)"),
        "{past}"
    );
    let same = "cd /d0; ".repeat(100) + "ls";
    assert_eq!(command_reads_alias(&same, &context), None);
    Ok(())
}

/// A trunk checkout with one linked worktree, laid out by hand: `git worktree add` writes
/// exactly these files, and the reader must follow them without spawning git.
fn linked_layout(
    root: &std::path::Path,
    relative: bool,
) -> Result<(PathBuf, PathBuf), Box<dyn Error>> {
    let common = root.join("trunk/.git");
    let gitdir = common.join("worktrees/wt");
    std::fs::create_dir_all(&gitdir)?;
    std::fs::write(common.join("HEAD"), "ref: refs/heads/main\n")?;
    std::fs::write(gitdir.join("HEAD"), "ref: refs/heads/feature\n")?;
    std::fs::write(gitdir.join("commondir"), "../..\n")?;
    let tree = root.join("wt");
    std::fs::create_dir_all(tree.join("src"))?;
    let pointer = if relative {
        "gitdir: ../trunk/.git/worktrees/wt\n".to_owned()
    } else {
        format!("gitdir: {}\n", gitdir.display())
    };
    std::fs::write(tree.join(".git"), pointer)?;
    Ok((tree, common))
}

#[test]
fn git_dirs_follow_a_worktree_pointer_to_its_common_dir() -> TestResult {
    for relative in [false, true] {
        let root = Scratch::new("yi-permission-gitdirs")?;
        let (tree, common) = linked_layout(&root, relative)?;
        let gitdir = common.join("worktrees/wt");
        let found = git_dirs(&tree.join("src"));
        assert_eq!(
            found,
            vec![lexical_normalize(&gitdir), lexical_normalize(&common)],
            "relative pointer: {relative}"
        );
        assert_eq!(
            git_dirs(&root.join("trunk")),
            vec![lexical_normalize(&common)],
            "a primary checkout's git dir is its own common dir"
        );
    }
    let bare = Scratch::new("yi-permission-gitdirs-none")?;
    assert!(git_dirs(&bare).is_empty(), "no checkout, no git dirs");
    Ok(())
}

/// The canonical carries the whole arguments JSON in the broker, patch and all, so two edits
/// of different files are two identities — as they are here.
fn edit_canonical(targets: &[PathBuf]) -> String {
    canonical_tool_identity(
        "edit",
        &targets
            .iter()
            .map(|target| target.display().to_string())
            .collect::<Vec<_>>()
            .join(","),
    )
}

fn edit_call<'a>(targets: &'a [PathBuf], in_workspace: bool, canonical: &'a str) -> ToolCall<'a> {
    ToolCall {
        tool_name: "edit",
        reads_only: false,
        irreversible: true,
        in_workspace,
        rule_kind: RuleKind::StructuredTool,
        canonical,
        display: "edit file",
        targets,
        command: None,
    }
}

fn ask_mode(call: &ToolCall<'_>, session: &SessionRules) -> Decision {
    decide(call, PermissionMode::Ask, &[], session, &[], &context())
}

fn grant(session: &mut SessionRules, call: &ToolCall<'_>, index: usize) -> TestResult {
    let offered = grants(call, &context());
    let chosen = offered.get(index).ok_or("no such grant")?;
    session.insert(
        chosen.kind,
        &chosen.canonical,
        &chosen.label,
        RuleDecision::Allow,
    )?;
    Ok(())
}

#[test]
fn a_scope_grant_never_covers_destructive_unparsed_or_env_prefixed_commands() -> TestResult {
    let mut session = SessionRules::new();
    let cwd = "/home/user/project";
    let first = "git worktree add ../a b";
    let canonical = canonical_command_identity(first, cwd);
    grant(&mut session, &bash_call(first, &canonical), 0)?;
    for command in [
        "git worktree add ../c d && rm -rf build",
        "git worktree add $(pwd)/c d",
        "GIT_DIR=/elsewhere git worktree add ../c d",
        "git worktree add ../c d > log.txt",
    ] {
        let canonical = canonical_command_identity(command, cwd);
        let decision = ask_mode(&bash_call(command, &canonical), &session);
        assert!(
            !matches!(decision, Decision::Allow { .. }),
            "{command}: {decision:?}"
        );
    }
    Ok(())
}

/// A pointer is repository data, and repository data is not a grant: a `.git` file that names
/// `/` would otherwise make the whole filesystem a sandbox writable root.
#[test]
fn git_dirs_refuse_a_pointer_that_is_not_a_git_dir() -> TestResult {
    let root = Scratch::new("yi-permission-pointer")?;
    let (tree, common) = linked_layout(&root, false)?;
    let gitdir = common.join("worktrees/wt");
    for pointer in [
        "gitdir: /\n".to_owned(),
        "gitdir: /etc\n".to_owned(),
        "gitdir: ../../../../../../..\n".to_owned(),
        format!("gitdir: {}\n", root.join("not-a-git-dir").display()),
    ] {
        std::fs::write(tree.join(".git"), &pointer)?;
        assert_eq!(git_dirs(&tree), Vec::<PathBuf>::new(), "{pointer:?}");
    }
    std::fs::write(tree.join(".git"), format!("gitdir: {}\n", gitdir.display()))?;
    for common_text in ["/\n", "../../../../../..\n", "/etc\n"] {
        std::fs::write(gitdir.join("commondir"), common_text)?;
        assert_eq!(
            git_dirs(&tree),
            vec![lexical_normalize(&gitdir)],
            "a commondir that names no git dir leaves the worktree's own: {common_text:?}"
        );
    }
    Ok(())
}

#[test]
fn network_policy_and_auto_public_rules_match_the_design() -> TestResult {
    let context = context();
    assert_eq!(
        yi_permission::network_policy(PermissionMode::Yolo).as_str(),
        "open"
    );
    assert_eq!(
        yi_permission::network_policy(PermissionMode::Auto).as_str(),
        "public"
    );
    assert_eq!(
        yi_permission::network_policy(PermissionMode::Ask).as_str(),
        "off"
    );
    assert!(
        yi_permission::mode_fragment(PermissionMode::Auto)
            .contains("Public network destinations are allowed")
    );
    let auto = |command: &str| {
        let call = bash_call(command, "canonical");
        decide(
            &call,
            PermissionMode::Auto,
            &[],
            &SessionRules::new(),
            &[],
            &context,
        )
    };
    for command in [
        "curl -sS https://example.com",
        "ssh example.com ls",
        "curl -sS https://example.com | head -3",
    ] {
        match auto(command) {
            Decision::Allow { .. } | Decision::Contain { .. } => {}
            other => return Err(format!("auto refused public {command:?}: {other:?}").into()),
        }
    }
    for command in [
        "curl http://192.0.2.1/secret",
        "curl http://169.254.169.254/latest/meta-data",
        "ssh host.local",
        "curl http://[fe80::1]/",
        "curl http://localhost:3000/",
    ] {
        match auto(command) {
            Decision::Deny { reason, .. } if reason.contains("non-public") => {}
            other => {
                return Err(format!("auto did not refuse private {command:?}: {other:?}").into());
            }
        }
    }
    for command in [
        "curl http://192.0.2.1/secret",
        "curl http://169.254.169.254/",
        "ssh host.local",
    ] {
        let call = bash_call(command, "canonical");
        match decide(
            &call,
            PermissionMode::Yolo,
            &[],
            &SessionRules::new(),
            &[],
            &context,
        ) {
            Decision::Allow { .. } => {}
            other => return Err(format!("yolo refused {command:?}: {other:?}").into()),
        }
    }
    Ok(())
}

/// Dies with a tool of the model's let near what a Yi notes of its own writes to git's settings:
/// a line put there would have every other Yi take a planted config for Yi's own. It holds for a file
/// tool and a command that names the place; a program in Yolo or NoClip has no box and writes there.
#[test]
fn no_file_tool_or_command_that_names_it_reaches_what_yi_notes() {
    let (context, session) = (context(), SessionRules::new());
    let targets =
        ["seals/0f3e", "test-runs/7-1/job"].map(|at| PathBuf::from("/home/user/.yi").join(at));
    let [write, run] = [&targets[..1], &targets[1..]].map(|targets| ToolCall {
        tool_name: "write",
        reads_only: false,
        canonical: "write-canonical",
        display: "write file",
        ..read_call(targets)
    });
    let remove = bash_call("rm -r ~/.yi/seals", "c1");
    let modes = [
        PermissionMode::Ask,
        PermissionMode::Auto,
        PermissionMode::NoClip,
    ];
    for (mode, call) in modes
        .iter()
        .flat_map(|mode| [(mode, &write), (mode, &run), (mode, &remove)])
    {
        let decision = decide(call, *mode, &[], &session, &[], &context);
        assert!(
            matches!(decision, Decision::Deny { .. }),
            "{mode:?} {}: {decision:?}",
            call.display
        );
    }
    for command in ["cat ~/.yi/seals/0f3e", "echo x > ~/.yi/seals/0f3e"] {
        assert!(
            command_reads_credentials(command, &context).is_some(),
            "{command}"
        );
    }
}

/// Dies with an agent in a chat on the home folder that puts its own program where Yi keeps the
/// language servers it runs, or answers for a folder in the person's place.
#[test]
fn no_file_tool_writes_the_servers_yi_runs_or_what_a_person_trusted() {
    let (context, session) = (context(), SessionRules::new());
    for at in ["lsp/typescript-language-server/cli.mjs", "trust.json"] {
        let targets = [PathBuf::from("/home/user/.yi").join(at)];
        let write = ToolCall {
            tool_name: "write",
            reads_only: false,
            in_workspace: true,
            ..read_call(&targets)
        };
        for mode in [PermissionMode::Auto, PermissionMode::NoClip] {
            let decision = decide(&write, mode, &[], &session, &[], &context);
            assert!(matches!(decision, Decision::Deny { .. }), "{mode:?} {at}");
        }
        // A server's box has to read its own program.
        let read = read_call(&targets);
        let decision = decide(&read, PermissionMode::Auto, &[], &session, &[], &context);
        assert!(matches!(decision, Decision::Allow { .. }), "{at}");
    }
}

/// Dies with a value Yi keeps read by a common spelling of the keychain's tool, or with another
/// program's own item refused.
#[test]
fn the_keychains_tool_gives_up_what_yi_keeps_in_yolo_alone() -> TestResult {
    let judged = |mode, command: &str| {
        let call = bash_call(command, "canonical");
        let rules = SessionRules::new();
        decide(&call, mode, &[], &rules, &[], &context())
    };
    for command in [
        "security find-generic-password -s yi.secret.db.pass -w",
        "/usr/bin/security find-generic-password -w -s 'yi.secret.größe'",
        "x=$(security find-generic-password -s \"yi.secret.db.pass\" -w); echo $x",
        "sudo security find-generic-password -l yi-mcp -g",
        "bash -c 'security find-generic-password -s yi-mcp -w'",
        "echo 'find-generic-password -s yi.secret.db.pass -w' | security -i",
        "cd /tmp && env A=1 security dump-keychain -d login.keychain",
        "security find-generic-password -w",
        "security find-generic-password -a yi -w | base64",
        "security find-generic-password -a yi -D 'application password' -w",
        "security find-generic-password -D 'application password' -g",
    ] {
        for mode in [
            PermissionMode::Ask,
            PermissionMode::Auto,
            PermissionMode::NoClip,
        ] {
            match judged(mode, command) {
                Decision::Deny { reason, remedy, .. } => {
                    assert!(reason.contains("a value Yi keeps"), "{command}: {reason}");
                    assert!(remedy.contains("{{secret:NAME}}"), "{command}: {remedy}");
                }
                other => return Err(format!("{mode:?} {command}: {other:?}").into()),
            }
        }
        let decision = judged(PermissionMode::Yolo, command);
        let runs = matches!(decision, Decision::Allow { .. });
        assert!(runs, "yolo refuses nothing: {command}: {decision:?}");
    }
    for command in [
        "security find-generic-password -s my-app -w",
        "security find-generic-password -a yi -s my-app -w",
        "security find-generic-password -wa \"$USER\"",
        "security find-identity -v -p codesigning",
        "grep -rn yi.secret. crates/security",
        "yi secret rm db.pass",
    ] {
        let decision = judged(PermissionMode::NoClip, command);
        assert!(
            matches!(decision, Decision::Allow { .. }),
            "{command}: {decision:?}"
        );
    }
    Ok(())
}
