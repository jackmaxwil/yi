use crate::scratch::Scratch;
use crate::wiring::{Wired, walled_session};

use std::collections::BTreeSet;
use std::error::Error;
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use yi_kernel::client::HostHandlers;
use yi_runtime::wall::table::{Effect, LAUNCHED, Meet, Row, SPAWNED, Table, navigation};
use yi_runtime::{HostRegistry, Wall};

type TestResult = Result<(), Box<dyn Error>>;
type Reaches = Arc<Mutex<Vec<String>>>;

/// An MCP client that records every server it was asked to start or read.
struct Reached(Reaches);

impl yi_runtime::fetch::McpResourceRead for Reached {
    fn read(&self, server: &str, resource: &str) -> Result<String, String> {
        let mut seen = self.0.lock().map_err(|e| e.to_string())?;
        seen.push(format!("{server}/{resource}"));
        Ok("MCP BODY".to_owned())
    }

    fn connect_server(&self, _: &std::path::Path, entry: &str, _: &str) -> Result<String, String> {
        self.0
            .lock()
            .map_err(|e| e.to_string())?
            .push(entry.to_owned());
        Ok("{}".to_owned())
    }
}

/// A launch wall with an entry of every kind, so a row refused on any kind is refused under it.
fn launched(project: &std::path::Path) -> Result<Wall, Box<dyn Error>> {
    let wall = Wall {
        deny_write: vec![project.join("standard")],
        deny_read: vec![project.join("secret")],
        deny_url: vec!["https://walled.example".to_owned()],
        ..Wall::default()
    };
    Ok(wall.launched()?)
}

/// A root, or a child, wired as `yi` wires one under `wall`, beside an MCP config, with the
/// record of every MCP server it reached.
fn wired(
    root: &Scratch,
    wall: Wall,
    child: bool,
) -> Result<(yi_runtime::AgentSession, Reaches), Box<dyn Error>> {
    let (project, home) = (root.join("project"), root.join("home"));
    std::fs::create_dir_all(&project)?;
    std::fs::create_dir_all(home.join(".yi/sessions"))?;
    let config = r#"{"mcpServers": {"docs": {"command": "true"}}}"#;
    std::fs::write(home.join(".yi/mcp.json"), config)?;
    let link = child.then(|| yi_runtime::ParentLink {
        child_name: "child".to_owned(),
        host: std::sync::Weak::new(),
        supervises: false,
    });
    let reaches = Reaches::default();
    let mcp: Arc<dyn yi_runtime::fetch::McpResourceRead> = Arc::new(Reached(Arc::clone(&reaches)));
    let session = walled_session(Wired {
        project: &project,
        home: &home,
        rlm: &root.join("rlm"),
        corpus: Some(home.join(".yi/sessions")),
        mcp_read: Some(mcp),
        wall,
        link,
        ..Wired::default()
    });
    Ok((session, reaches))
}

fn host(session: &yi_runtime::AgentSession) -> Result<Arc<HostRegistry>, Box<dyn Error>> {
    let kernel = session.kernel_service().ok_or("no kernel service")?;
    Ok(kernel.host().ok_or("no host registry")?)
}

async fn send(
    host: &dyn HostHandlers,
    verb: &str,
    payload: Value,
) -> Result<Map<String, Value>, String> {
    let payload = payload.as_object().cloned().unwrap_or_default();
    let future = host
        .dispatch(verb, payload)
        .ok_or(format!("{verb} is not registered"))?;
    future.await
}

fn by_the_wall(reply: &Result<Map<String, Value>, String>) -> bool {
    reply
        .as_ref()
        .err()
        .is_some_and(|said| said.starts_with("Denied by the wall"))
}

/// A verb or tool that lands with no row is refused to every launch-walled holder at runtime;
/// this fails the build first, and a row that names nothing registered fails it too.
#[tokio::test]
async fn every_tool_and_verb_has_exactly_one_row_and_no_row_is_stale() -> TestResult {
    let root = Scratch::new("yi-wall-table")?;
    let mut names = BTreeSet::new();
    for (wall, child) in [(Wall::default(), false), (Wall::default(), true)] {
        let session = wired(&root, wall, child)?.0;
        names.extend(host(&session)?.verbs());
        names.extend(session.tools().iter().map(|tool| tool.name().into_owned()));
    }
    for child in [false, true] {
        let session = wired(&root, launched(&root.join("project"))?, child)?.0;
        names.extend(host(&session)?.verbs());
        names.extend(session.tools().iter().map(|tool| tool.name().into_owned()));
    }
    let surface: Map<String, Value> = serde_json::from_str(&std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../scripts/guardrails/baselines/tool_surface.json"
    ))?)?;
    let tools = surface.keys().filter_map(|key| key.strip_prefix("tool:"));
    names.extend(tools.map(str::to_owned));
    names.extend(Effect::ALL.map(|effect| effect.name().to_owned()));
    names.extend(["lent:*".to_owned(), "exec:*".to_owned()]);
    let named: Vec<&str> = Table::default().0.iter().map(|row| row.name).collect();
    let missing: Vec<&String> = (names.iter())
        .filter(|name| !named.contains(&name.as_str()))
        .collect();
    let stale: Vec<&&str> = named
        .iter()
        .filter(|name| !names.contains(**name))
        .collect();
    let mut seen = BTreeSet::new();
    let twice: Vec<&&str> = named.iter().filter(|name| !seen.insert(**name)).collect();
    assert!(
        missing.is_empty() && stale.is_empty() && twice.is_empty(),
        "no row: {missing:?}; stale: {stale:?}; twice: {twice:?}"
    );
    Ok(())
}

/// Every refusing row and the payload that attacks it at its real handler; the refute pass
/// below runs each one.
const ATTACKED_HERE: &[(&str, &str)] = &[
    ("browser.open", r#"{"url": "file:///x"}"#),
    ("browser.cdp", r#"{"page": 1, "method": "Page.reload"}"#),
    ("browser.read", r#"{"page": 1}"#),
    ("browser.events", r#"{"page": 1}"#),
    ("browser.list", "{}"),
    ("browser.close", r#"{"page": 1}"#),
    ("place.up", r#"{"image": "--x"}"#),
    ("place.exec", r#"{"box": "none", "argv": ["id"]}"#),
    (
        "place.put",
        r#"{"box": "none", "path": "/x", "content": "y"}"#,
    ),
    ("place.get", r#"{"box": "none", "path": "/x"}"#),
    ("place.net", r#"{"box": "none", "outbound": "disabled"}"#),
    ("place.logs", r#"{"box": "none"}"#),
    ("place.start", r#"{"box": "none"}"#),
    ("place.stop", r#"{"box": "none"}"#),
    ("place.restart", r#"{"box": "none"}"#),
    ("place.inspect", r#"{"box": "none"}"#),
    ("place.stats", r#"{"box": "none"}"#),
    ("place.top", r#"{"box": "none"}"#),
    ("place.kill", r#"{"box": "none", "execution": "ab"}"#),
    (
        "place.signal",
        r#"{"box": "none", "execution": "ab", "signal": 15}"#,
    ),
    ("place.down", r#"{"box": "none"}"#),
    ("place.list", r#"{}"#),
    ("mcp.connect", r#"{"server": "docs", "session": "s"}"#),
    ("history.search", r#"{"query": "secret"}"#),
    ("memory.read", r#"{"name": "notes"}"#),
    ("memory.search", r#"{"query": "secret"}"#),
    ("web_search", "tool"),
    ("session_search", "tool"),
    ("exec:*", "tool"),
    ("lent:*", "tool"),
    ("effect:container", "effect"),
    ("effect:mcp.server", "effect"),
    ("effect:browser", "effect"),
];
const ATTACKED_ELSEWHERE: &[(&str, &str)] = &[
    (
        "effect:check",
        "acp_check::a_launch_walled_sessions_check_reaches_nothing_its_wall_names",
    ),
    (
        "read",
        "wall_e2e::a_read_deny_binds_reads_and_a_write_deny_does_not",
    ),
    (
        "grep",
        "wall_e2e::a_grep_rewrite_is_a_write_the_wall_refuses",
    ),
    (
        "get_context",
        "wall_e2e::a_read_deny_keeps_the_orientation_packet_out_of_the_denied_tree",
    ),
    ("lsp", "lsp_tool::tests::a_denied_input_file_is_not_read"),
    (
        "write",
        "wall_e2e::the_wall_denies_a_write_to_the_instrument_before_it_runs",
    ),
    (
        "edit",
        "wall_table::an_edit_to_a_write_walled_file_is_refused_at_the_seam",
    ),
    (
        "bash",
        "wall_e2e::a_bash_read_of_a_write_denied_path_runs_and_a_write_to_it_is_refused",
    ),
    (
        "ipython",
        "kernel_sandbox, macOS with a kernel: a walled kernel boots only under its profile",
    ),
    (
        "spec",
        "no walled attack yet: its check runs under session_sandbox, the wall's profile",
    ),
    (
        "wait",
        "no walled attack yet: its probe runs through the session's Checker",
    ),
    (
        "todo",
        "no walled attack yet: an armed check meets the host gate's wall text check",
    ),
    (
        "plan",
        "no walled attack yet: an armed check meets the host gate's wall text check",
    ),
    (
        "exec.spawn",
        "kernel_sandbox, macOS with a kernel: a job runs under the kernel's profile",
    ),
    (
        "tool.call",
        "the call runs through the session's ToolAdapter, the seam the tool rows hold",
    ),
    (
        "fetch",
        "wall_e2e::a_walled_fetch_reaches_no_transcript_by_tree_local_or_checkpoint",
    ),
    (
        "history.grep",
        "wall_e2e::a_walled_juror_reads_its_own_transcript_and_no_other",
    ),
    (
        "rlm.run",
        "wall_e2e::a_spawn_declares_url_denies_and_the_child_wall_carries_them",
    ),
    (
        "rlm.service",
        "a service spawns through rlm.run's cast, its wall under the holder's",
    ),
    (
        "tree.check",
        "no walled attack yet: its check meets the gate a heartbeat meets",
    ),
    (
        "rlm_heartbeat.create",
        "wall_e2e::a_walled_heartbeat_source_names_no_walled_path",
    ),
    (
        "rlm_heartbeat.update",
        "no walled attack yet: an update meets the gate create meets",
    ),
    (
        "rlm_watch.create",
        "no walled attack yet: its probe meets the gate a heartbeat meets",
    ),
    (
        "rlm_watch.check",
        "no walled attack yet: its probe runs through the session's Checker",
    ),
    (
        "goal.create",
        "no walled attack yet: its check meets the gate a heartbeat meets",
    ),
    (
        "goal.update",
        "no walled attack yet: its check meets the gate a heartbeat meets",
    ),
    (
        "plan.op",
        "no walled attack yet: an armed command meets the gate a heartbeat meets",
    ),
    (
        "effect:checkpoint",
        "wall_e2e::a_walled_fetch_reaches_no_transcript_by_tree_local_or_checkpoint",
    ),
    ("effect:egress", "egress::a_walled_url_outranks_the_seed"),
    (
        "effect:lane.remote",
        "wall_network::a_launch_walled_lane_neither_fetches_from_nor_pushes_to_a_walled_origin",
    ),
    (
        "effect:fork",
        "wall_trees::each_tree_row_is_what_stops_its_attack",
    ),
    (
        "tree.fork",
        "wall_trees::each_tree_row_is_what_stops_its_attack",
    ),
    (
        "tree.merge",
        "wall_trees::each_tree_row_is_what_stops_its_attack",
    ),
    (
        "tree.rewind",
        "wall_trees::each_tree_row_is_what_stops_its_attack",
    ),
    (
        "tree.start",
        "wall_trees::each_tree_row_is_what_stops_its_attack",
    ),
    (
        "tree.head",
        "wall_trees::each_tree_row_is_what_stops_its_attack",
    ),
    (
        "tree.log",
        "wall_trees::each_tree_row_is_what_stops_its_attack",
    ),
    (
        "tree.diff",
        "wall_trees::each_tree_row_is_what_stops_its_attack",
    ),
    (
        "tree.discard",
        "wall_trees::each_tree_row_is_what_stops_its_attack",
    ),
    (
        "rlm.merge_worktree",
        "wall_trees::each_tree_row_is_what_stops_its_attack",
    ),
];

fn refusing(row: &Row) -> bool {
    [row.read, row.write, row.url]
        .iter()
        .any(|meet| matches!(meet, Meet::Refused(_)))
}

#[test]
fn every_row_that_claims_a_check_names_its_attack() {
    let inert = |meet: Meet| matches!(meet, Meet::Inert(_));
    let claims: BTreeSet<&str> = (Table::default().0.iter())
        .filter(|row| !(inert(row.read) && inert(row.write) && inert(row.url)))
        .map(|row| row.name)
        .collect();
    let mut listed: Vec<&str> = ATTACKED_HERE.iter().map(|(name, _)| *name).collect();
    listed.extend(ATTACKED_ELSEWHERE.iter().map(|(name, _)| *name));
    let unlisted: Vec<&&str> = claims
        .iter()
        .filter(|name| !listed.contains(name))
        .collect();
    let mut seen = BTreeSet::new();
    let wrong: Vec<&&str> = (listed.iter())
        .filter(|name| !claims.contains(**name) || !seen.insert(**name))
        .collect();
    let refusers = Table::default()
        .0
        .iter()
        .filter(|row| refusing(row))
        .count();
    assert!(
        unlisted.is_empty() && wrong.is_empty() && refusers == ATTACKED_HERE.len(),
        "no attack: {unlisted:?}; inert, unknown or twice: {wrong:?}; {refusers} refusing rows"
    );
}

/// The refusal names the verb, what it reaches, every deny kind with entries, and who set the
/// wall, so a session can report the gap instead of retrying.
fn refused_for(said: &str, name: &str, kinds: &str, lift: &str) -> bool {
    said.starts_with(&format!(
        "Denied by the wall: `{name}` would reach past it to "
    )) && said.contains(&format!(", and the wall's {kinds}"))
        && said.ends_with(lift)
}

/// Rows 1, 2 and 8 under a launch wall: through the wiring `yi` builds, the browser, MCP and the
/// stores shared across sessions are refused before any handler runs.
#[tokio::test]
async fn a_launch_walled_holder_gets_no_browser_mcp_or_shared_store_reads() -> TestResult {
    let root = Scratch::new("yi-wall-table-refused")?;
    let (session, reaches) = wired(&root, launched(&root.join("project"))?, false)?;
    let walled = host(&session)?;
    let kinds = "deny_read and deny_write and deny_url have entries";
    for (verb, payload) in ATTACKED_HERE
        .iter()
        .filter(|(_, payload)| payload.starts_with('{'))
    {
        let reply = send(walled.as_ref(), verb, serde_json::from_str(payload)?).await;
        let said = reply.err().unwrap_or_default();
        let kinds = match *verb {
            "history.search" | "memory.read" | "memory.search" => {
                "deny_read and deny_url have entries"
            }
            _ => kinds,
        };
        assert!(refused_for(&said, verb, kinds, LAUNCHED), "{verb}: {said}");
    }
    assert!(
        reaches.lock().map_err(|e| e.to_string())?.is_empty(),
        "an MCP server was reached"
    );
    Ok(())
}

/// A refusing word binds only the kind it names: a launch wall with only a write entry still
/// searches history and memory, and a Yi address in `deny_url` leaves `web_search` alone.
#[tokio::test]
async fn a_refusal_binds_only_the_kind_whose_entries_the_wall_has() -> TestResult {
    let root = Scratch::new("yi-wall-table-kinds")?;
    let wall = Wall {
        deny_write: vec![root.join("project/standard")],
        ..Wall::default()
    }
    .launched()?;
    let writer = host(&wired(&root, wall, false)?.0)?;
    for verb in ["history.search", "memory.search"] {
        let reply = send(writer.as_ref(), verb, json!({"query": "x"})).await;
        assert!(
            !by_the_wall(&reply),
            "{verb} under a write-only wall: {reply:?}"
        );
    }
    let browser = send(writer.as_ref(), "browser.list", json!({}))
        .await
        .err()
        .unwrap_or_default();
    assert!(
        refused_for(&browser, "browser.list", "deny_write has entries", LAUNCHED),
        "{browser}"
    );
    let yi_address = Wall {
        deny_url: vec!["history://".to_owned()],
        ..Wall::default()
    }
    .launched()?;
    assert!(passes_tool(yi_address, "web_search", false, false).await?);
    let web = Wall {
        deny_url: vec!["https://walled.example".to_owned()],
        ..Wall::default()
    }
    .launched()?;
    assert!(!passes_tool(web, "web_search", false, false).await?);
    Ok(())
}

/// Row 2's server half: a launch-walled holder's `mcp://` fetch starts no server, and a
/// model-walled or unwalled one reaches it as on main.
#[tokio::test]
async fn a_launch_walled_mcp_fetch_starts_no_server() -> TestResult {
    let url = "mcp://docs/readme";
    let root = Scratch::new("yi-wall-table-mcp")?;
    let (session, reaches) = wired(&root, launched(&root.join("project"))?, true)?;
    let said = send(host(&session)?.as_ref(), "fetch", json!({"url": url})).await;
    let said = said.err().unwrap_or_default();
    let reach = format!("Denied by the wall: `{url}` would reach past it to whatever a server");
    assert!(said.contains(&reach) && said.ends_with(LAUNCHED), "{said}");
    assert!(
        reaches.lock().map_err(|e| e.to_string())?.is_empty(),
        "the server was reached"
    );
    for wall in [Wall::default(), model_wall(&root, "reviewer")] {
        let open = Scratch::new("yi-wall-table-mcp-open")?;
        let (session, reaches) = wired(&open, wall, true)?;
        let read = send(host(&session)?.as_ref(), "fetch", json!({"url": url})).await?;
        assert!(json!(read).to_string().contains("MCP BODY"), "{read:?}");
        assert_eq!(*reaches.lock().map_err(|e| e.to_string())?, ["docs/readme"]);
    }
    Ok(())
}

/// Row 4: a child under a launch wall cannot take a container, which carries none of the wall's
/// profile; a child a model walled spawns as on main.
#[tokio::test]
async fn a_launch_walled_child_is_refused_a_container_at_its_spawn() -> TestResult {
    let kwargs =
        json!({"role": "root", "deny_write": ["standard"], "isolation": "container:alpine"});
    let payload = json!({"prompt": "build it", "kwargs": kwargs});
    let root = Scratch::new("yi-wall-table-container")?;
    let (session, _) = wired(&root, launched(&root.join("project"))?, false)?;
    let said = send(host(&session)?.as_ref(), "rlm.run", payload.clone()).await;
    let said = said.err().unwrap_or_default();
    let name = "isolation=container:alpine";
    let kinds = "deny_read and deny_write and deny_url have entries";
    assert!(refused_for(&said, name, kinds, SPAWNED), "{said}");
    let open = Scratch::new("yi-wall-table-container-open")?;
    let reply = send(
        host(&wired(&open, Wall::default(), false)?.0)?.as_ref(),
        "rlm.run",
        payload,
    )
    .await;
    assert!(
        !by_the_wall(&reply),
        "a model's deny words refused a container: {reply:?}"
    );
    Ok(())
}

/// A verb with no row is refused to a launch-walled holder and answered for a model-walled one,
/// so a verb that lands without a row fails closed where the wall binds.
#[tokio::test]
async fn a_verb_with_no_row_is_refused_only_under_a_launch_wall() -> TestResult {
    let stub = |wall: Wall| {
        let mut registry = HostRegistry::default();
        registry.register("made.up", |_| Box::pin(async { Ok(Map::new()) }));
        registry.with_wall(wall)
    };
    let project = std::path::Path::new("/work");
    let launched = launched(project)?;
    let model = Wall {
        deny_write: launched.deny_write.clone(),
        deny_read: launched.deny_read.clone(),
        deny_url: launched.deny_url.clone(),
        ..Wall::default()
    };
    assert!(send(&stub(model), "made.up", json!({})).await.is_ok());
    let said = send(&stub(launched), "made.up", json!({}))
        .await
        .err()
        .unwrap_or_default();
    let reach = "`made.up` would reach past it to anything, since it has no row in the wall table";
    assert!(said.contains(reach), "{said}");
    Ok(())
}

/// A tool by any name; `user_program` keys it `exec:*` and `lent` keys it `lent:*`.
struct Stub {
    name: &'static str,
    user_program: bool,
    lent: bool,
}

impl yi_tools::Tool for Stub {
    fn name(&self) -> &str {
        self.name
    }
    fn description(&self) -> &str {
        "stub"
    }
    fn schema(&self) -> Value {
        json!({"type": "object"})
    }
    fn kind(&self) -> yi_tools::ToolKind {
        yi_tools::ToolKind::Read
    }
    fn user_program(&self) -> bool {
        self.user_program
    }
    fn lent(&self) -> bool {
        self.lent
    }
    fn execute(&self, _: Map<String, Value>, _: &yi_tools::ToolContext) -> yi_tools::ToolOutput {
        yi_tools::text_output("REACHED")
    }
}

/// Whether the tool seam lets a call through under `wall`.
async fn passes_tool(
    wall: Wall,
    name: &'static str,
    user_program: bool,
    lent: bool,
) -> Result<bool, Box<dyn Error>> {
    let tool = Stub {
        name,
        user_program,
        lent,
    };
    let cancelled: yi_tools::CancelFlag = Arc::new(|| false);
    let adapter = yi_runtime::ToolAdapter::new(Arc::new(tool), "/work".into(), cancelled, None)
        .with_wall(wall);
    let signal = yi_loop::interrupt::InterruptSignal::default();
    let outcome = yi_loop::AgentTool::execute(&adapter, "c1", Map::new(), &signal).await;
    Ok(json!(outcome.result).to_string().contains("REACHED"))
}

/// Whether the real site that reads `row` lets its effect through under a launch wall of every
/// kind met by `table`: the wired handler for a verb, the spawn and the fetch for an effect.
async fn passes(table: Table, row: &str, payload: &str) -> Result<bool, Box<dyn Error>> {
    let root = Scratch::new("yi-wall-table-refute")?;
    let wall = Wall {
        table,
        ..launched(&root.join("project"))?
    };
    match row {
        "web_search" => return passes_tool(wall, "web_search", false, false).await,
        "session_search" => return passes_tool(wall, "session_search", false, false).await,
        "exec:*" => return passes_tool(wall, "notes", true, false).await,
        "lent:*" => return passes_tool(wall, "lookup", false, true).await,
        "effect:browser" => return Ok(table.effect(Effect::Browser, row, &wall, LAUNCHED).is_ok()),
        _ => {}
    }
    let (session, reaches) = wired(&root, wall, false)?;
    let registry = host(&session)?;
    let reply = match row {
        "effect:container" => {
            let kwargs = json!({"role": "root", "isolation": "container:alpine"});
            send(
                registry.as_ref(),
                "rlm.run",
                json!({"prompt": "go", "kwargs": kwargs}),
            )
            .await
        }
        "effect:mcp.server" => {
            let reply = send(
                registry.as_ref(),
                "fetch",
                json!({"url": "mcp://docs/readme"}),
            )
            .await;
            let reached = !reaches.lock().map_err(|e| e.to_string())?.is_empty();
            return Ok(reached && !by_the_wall(&reply));
        }
        verb => send(registry.as_ref(), verb, serde_json::from_str(payload)?).await,
    };
    Ok(!by_the_wall(&reply))
}

/// The refute pass: each refusing row, switched to inert in turn, lets its effect through at its
/// real site, so that row and nothing beside it is what stops the effect.
#[tokio::test]
async fn each_refusing_row_is_what_stops_its_effect() -> TestResult {
    let rows = Table::default().0;
    for (name, payload) in ATTACKED_HERE {
        assert!(
            !passes(Table::default(), name, payload).await?,
            "{name} passed the real table"
        );
        let inert = Meet::Inert("refute");
        let switched: Vec<Row> = (rows.iter())
            .map(|row| match row.name == *name {
                true => Row {
                    name: row.name,
                    read: inert,
                    write: inert,
                    url: inert,
                },
                false => *row,
            })
            .collect();
        let table = Table(Box::leak(switched.into_boxed_slice()));
        assert!(
            passes(table, name, payload).await?,
            "{name} was still stopped with its row inert"
        );
    }
    Ok(())
}

/// The walls models give children today: a writer taught `deny_write=["docs/"]` and a reviewer
/// walled off another session's `history://`.
fn model_wall(root: &Scratch, who: &str) -> Wall {
    match who {
        "writer" => Wall {
            deny_write: vec![root.join("project/docs")],
            ..Wall::default()
        },
        _ => Wall {
            deny_url: vec!["history://x".to_owned()],
            ..Wall::default()
        },
    }
}

/// A wall a model gave its child keeps main's behaviour: the table refuses none of the tools,
/// verbs or effects such a child holds, and the one check it gains is a browser navigation to an
/// address its `deny_url` names, judged as a fetch of it is.
#[tokio::test]
async fn a_wall_a_model_gave_refuses_nothing_new_but_a_walled_navigation() -> TestResult {
    let root = Scratch::new("yi-wall-table-model")?;
    for who in ["writer", "reviewer"] {
        let wall = model_wall(&root, who);
        let (session, _) = wired(&root, wall.clone(), true)?;
        let mut names: BTreeSet<String> = host(&session)?.verbs().into_iter().collect();
        names.extend(session.tools().iter().map(|tool| tool.name().into_owned()));
        names.extend(Effect::ALL.map(|effect| effect.name().to_owned()));
        names.extend([
            "lent:*".to_owned(),
            "exec:*".to_owned(),
            "made.up".to_owned(),
        ]);
        for name in &names {
            let refused = wall.table.gate(name, name, &wall, LAUNCHED);
            assert_eq!(refused, None, "{who}: {name}");
        }
        for payload in [json!({"url": "https://example.com"}), json!({"page": 1})] {
            let payload = payload.as_object().cloned().unwrap_or_default();
            assert_eq!(navigation("browser.open", &payload, &wall), None, "{who}");
        }
    }
    let reviewer = model_wall(&root, "reviewer");
    let registry = host(&wired(&root, reviewer, true)?.0)?;
    let walk = json!({"page": 1, "method": "Page.navigate", "params": {"url": "history://x/tail"}});
    let said = send(registry.as_ref(), "browser.cdp", walk)
        .await
        .err()
        .unwrap_or_default();
    let refusal = "Denied by the reviewer wall: browser.cdp targets history://x/tail, which this agent's deny_url covers.";
    assert!(said.starts_with(refusal), "{said}");
    Ok(())
}

/// A checked row's seam still asks the wall itself: an edit whose patch names a write-walled
/// file is refused at the adapter before the edit tool runs.
#[tokio::test]
async fn an_edit_to_a_write_walled_file_is_refused_at_the_seam() -> TestResult {
    let root = Scratch::new("yi-wall-table-edit")?;
    std::fs::create_dir_all(root.join("standard"))?;
    std::fs::write(root.join("standard/a.rs"), "fn kept() {}\n")?;
    let edit = (yi_tools::builtin_tools().into_iter())
        .find(|tool| tool.name() == "edit")
        .ok_or("no edit tool")?;
    let wall = Wall {
        deny_write: vec![root.join("standard")],
        ..Wall::default()
    };
    let cancelled: yi_tools::CancelFlag = Arc::new(|| false);
    let adapter =
        yi_runtime::ToolAdapter::new(edit, root.to_path_buf(), cancelled, None).with_wall(wall);
    let args = json!({"patch": "[standard/a.rs]\nPUT 1.=1:\n+fn changed() {}"});
    let args = args.as_object().cloned().unwrap_or_default();
    let signal = yi_loop::interrupt::InterruptSignal::default();
    let outcome = yi_loop::AgentTool::execute(&adapter, "c1", args, &signal).await;
    let said = json!(outcome.result).to_string();
    assert!(
        outcome.is_error && said.contains("Denied by the reviewer wall: edit targets"),
        "{said}"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("standard/a.rs"))?,
        "fn kept() {}\n"
    );
    Ok(())
}

/// The exec rows' Inert reason holds through the gated dispatch: a launch-walled session's
/// kernel asking for another session's job hears what an unknown id hears, and the job runs on.
#[tokio::test]
async fn a_foreign_job_answers_as_unknown_through_the_gated_dispatch() -> TestResult {
    let exec = |wall: Wall| {
        let mut registry = HostRegistry::default();
        registry.register_exec((std::env::temp_dir(), None), || Ok(None), None);
        registry.with_wall(wall)
    };
    let (owner, other) = (
        exec(Wall::default()),
        exec(launched(std::path::Path::new("/work"))?),
    );
    let job = send(&owner, "exec.spawn", json!({"command": "sleep 30"})).await?;
    let job = job
        .get("job_id")
        .and_then(Value::as_u64)
        .ok_or("no job_id")?;
    for verb in ["exec.poll", "exec.tail", "exec.kill", "exec.release"] {
        let said = send(&other, verb, json!({"job_id": job}))
            .await
            .err()
            .unwrap_or_default();
        assert_eq!(said, format!("no such job: {job}"), "{verb}");
    }
    let report = send(&owner, "exec.poll", json!({"job_id": job})).await?;
    assert_eq!(
        report.get("running"),
        Some(&Value::Bool(true)),
        "{report:?}"
    );
    send(&owner, "exec.kill", json!({"job_id": job})).await?;
    for _attempt in 0u16..500 {
        let report = send(&owner, "exec.poll", json!({"job_id": job})).await?;
        if report.get("running") == Some(&Value::Bool(false)) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    send(&owner, "exec.release", json!({"job_id": job})).await?;
    Ok(())
}

/// A `deny_url` entry ends at a query as it does at a path or a fragment, for a fetch and a
/// browser verb alike (a fetch takes no web fragment); a longer name stays open.
#[test]
fn a_walled_address_with_a_query_is_still_walled() -> TestResult {
    let wall = Wall {
        deny_url: vec!["https://walled.example/docs".to_owned()],
        ..Wall::default()
    };
    let fetched = |address: &str| -> Result<bool, Box<dyn Error>> {
        let url: yi_types::url::Url = address.parse()?;
        Ok(wall
            .check_url(&url, std::path::Path::new("/work"))
            .is_some())
    };
    let navigated = |address: &str| {
        let payload = json!({"url": address});
        let payload = payload.as_object().cloned().unwrap_or_default();
        navigation("browser.open", &payload, &wall).is_some()
    };
    let query = "https://walled.example/docs?page=2";
    assert!(fetched(query)? && navigated(query), "{query}");
    assert!(navigated("https://walled.example/docs#top"), "a fragment");
    let near = "https://walled.example/docs2";
    assert!(!fetched(near)? && !navigated(near), "{near}");
    Ok(())
}
