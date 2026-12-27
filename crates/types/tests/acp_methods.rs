//! `_yi/*` method results as `yi acp` wrote them at e90d332b6 (fixtures/acp/methods, request then
//! reply per pair), read back by a client of this version and by one a version older.
use std::error::Error;

use serde_json::Value;
use yi_types::acp_app::{AcpQuotaResult, AcpSecretResult, AcpSkillsResult};
use yi_types::acp_method::{
    AcpDaemonSessionList, AcpEmptyResult, AcpLspParams, AcpLspResult, AcpPinResult, AcpPlanResult,
    AcpReadParams, AcpReadResult, AcpRewindResult, AcpRewriteResult, AcpSessionList,
    AcpSettingsResult, AcpTextResult, AcpTodoResult, AcpTrackedResult, AcpWhyResult,
    AcpWorkerReplaceResult,
};
use yi_types::debug::{AcpDebugChanged, DebugAsk, DebugParams};
use yi_types::draft::{DraftParams, DraftResult};
use yi_types::edits::{EditsParams, EditsResult};
use yi_types::history::{HistoryParams, HistoryResult, HistoryRow};
use yi_types::lane::{MergeParams, MergeResult};
use yi_types::search::{SearchParams, SearchResult};
use yi_types::settle::{
    BringParams, BringResult, SettleAsk, SettleParams, SettleResult, WHOLE, left, place, text_of,
};
use yi_types::testing::{AcpTestsChanged, TestsParams};

type Through = fn(&Value) -> Result<Value, Box<dyn Error>>;

/// Decodes `result` as `T`, a stray key added, and hands back what `T` re-encodes.
fn through<T: serde::de::DeserializeOwned + serde::Serialize>(
    result: &Value,
) -> Result<Value, Box<dyn Error>> {
    let mut result = result.clone();
    if let Some(object) = result.as_object_mut() {
        object.insert("zzNewer".to_owned(), serde_json::json!([1.5, null]));
    }
    Ok(serde_json::to_value(serde_json::from_value::<T>(result)?)?)
}

/// Dies with a key renamed, a null dropped, or an extra map turned off on any method result.
#[test]
fn every_recorded_result_keeps_its_body_and_a_newer_key() -> Result<(), Box<dyn Error>> {
    let dir = crate::workspace_root()?.join("crates/types/tests/fixtures/acp/methods");
    let typed: [(&str, Through); 24] = [
        ("debug-v1.jsonl", through::<AcpDebugChanged>),
        ("draft-v1.jsonl", through::<DraftResult>),
        ("settle-v1.jsonl", through::<SettleResult>),
        ("bring-v1.jsonl", through::<BringResult>),
        ("lsp-v1.jsonl", through::<AcpLspResult>),
        ("lsp-v2.jsonl", through::<AcpLspResult>),
        ("lsp-v3.jsonl", through::<AcpLspResult>),
        ("search-v1.jsonl", through::<SearchResult>),
        ("edits-v1.jsonl", through::<EditsResult>),
        ("edits-v2.jsonl", through::<EditsResult>),
        ("../tests/tests-v1.jsonl", through::<AcpTestsChanged>),
        ("read-v1.jsonl", through::<AcpReadResult>),
        ("rewind-v1.jsonl", through::<AcpRewindResult>),
        ("todo-v1.jsonl", through::<AcpTodoResult>),
        ("child-answer-v1.jsonl", through::<AcpTextResult>),
        ("slash-v1.jsonl", through::<AcpTextResult>),
        ("heartbeat-v1.jsonl", through::<AcpTextResult>),
        ("tracked-v1.jsonl", through::<AcpTrackedResult>),
        ("why-v1.jsonl", through::<AcpWhyResult>),
        ("rewrite-v1.jsonl", through::<AcpRewriteResult>),
        ("session-list-v1.jsonl", through::<AcpSessionList>),
        ("../apps/secret-v1.jsonl", through::<AcpSecretResult>),
        ("../apps/quota-v1.jsonl", through::<AcpQuotaResult>),
        ("../apps/skills-v1.jsonl", through::<AcpSkillsResult>),
    ];
    let plan = [("plan-v1.jsonl", through::<AcpPlanResult> as _)];
    assert_eq!(checked(&dir, typed.into_iter().chain(plan))?, 104);
    Ok(())
}

/// Dies with a `_yi/read` key renamed: a client builds [`AcpReadParams`], and the worker reads
/// `address`, `offset` and `limit` by those names; a refused request's -1 no client can write.
#[test]
fn a_recorded_read_request_is_what_its_params_type_writes() -> Result<(), Box<dyn Error>> {
    let dir = crate::workspace_root()?.join("crates/types/tests/fixtures/acp/methods");
    let text = std::fs::read_to_string(dir.join("read-v1.jsonl"))?;
    let lines: Vec<&str> = text.lines().collect();
    for pair in lines.chunks(2) {
        let [request, reply] = pair else {
            return Err("a request without its reply".into());
        };
        if serde_json::from_str::<Value>(reply)?
            .get("result")
            .is_none()
        {
            continue;
        }
        let params = serde_json::from_str::<Value>(request)?["params"].clone();
        let typed: AcpReadParams = serde_json::from_value(params.clone())?;
        assert!(typed.extra.is_empty(), "a key no field names: {params}");
        assert_eq!(serde_json::to_value(typed)?, params);
    }
    Ok(())
}

/// Dies with a `_yi/draft` ask renamed or a hash moved to another key: an app of one version types
/// into a host of another by these names.
#[test]
fn a_recorded_draft_request_is_what_its_params_type_writes() -> Result<(), Box<dyn Error>> {
    let dir = crate::workspace_root()?.join("crates/types/tests/fixtures/acp/methods");
    let mut asks = 0_usize;
    for line in std::fs::read_to_string(dir.join("draft-v1.jsonl"))?.lines() {
        let frame: Value = serde_json::from_str(line)?;
        let Some(params) = frame.get("params") else {
            continue;
        };
        let typed: DraftParams = serde_json::from_value(params.clone())?;
        assert_eq!(&serde_json::to_value(typed)?, params);
        asks = asks.saturating_add(1);
    }
    assert_eq!(asks, 7);
    Ok(())
}

/// Dies the same way for a `_yi/tests` ask: an app of one version runs a host of another's tests.
#[test]
fn a_recorded_tests_request_is_what_its_params_type_writes() -> Result<(), Box<dyn Error>> {
    let dir = crate::workspace_root()?.join("crates/types/tests/fixtures/acp/tests");
    let mut asks = 0_usize;
    for line in std::fs::read_to_string(dir.join("tests-v1.jsonl"))?.lines() {
        let frame: Value = serde_json::from_str(line)?;
        let Some(params) = frame.get("params") else {
            continue;
        };
        let typed: TestsParams = serde_json::from_value(params.clone())?;
        assert_eq!(&serde_json::to_value(typed)?, params);
        asks = asks.saturating_add(1);
    }
    assert_eq!(asks, 10);
    Ok(())
}

/// Dies with a `_yi/debug` ask renamed: an app of one version drives a host of another by these.
#[test]
fn a_recorded_debug_request_is_what_its_params_type_writes() -> Result<(), Box<dyn Error>> {
    let dir = crate::workspace_root()?.join("crates/types/tests/fixtures/acp/methods");
    let mut asked = std::collections::BTreeSet::new();
    for line in std::fs::read_to_string(dir.join("debug-v1.jsonl"))?.lines() {
        let frame: Value = serde_json::from_str(line)?;
        let Some(params) = frame.get("params") else {
            continue;
        };
        let typed: DebugParams = serde_json::from_value(params.clone())?;
        if let DebugAsk::Break(mark) = &typed.ask {
            assert!(mark.extra.is_empty(), "kept on disk: {:?}", mark.extra);
        }
        assert_eq!(&serde_json::to_value(typed)?, params);
        asked.insert(params["do"].as_str().unwrap_or_default().to_owned());
    }
    // Every ask there is: a new one is recorded here too.
    assert_eq!(asked.len(), 20, "{asked:?}");
    Ok(())
}

/// Dies with a settle or bring ask renamed, a clash's texts or id moved, or a refused merge that no
/// longer names its files: an app of one version settles on a host of another by these.
#[test]
fn a_recorded_settle_and_merge_read_as_they_were_written() -> Result<(), Box<dyn Error>> {
    let dir = crate::workspace_root()?.join("crates/types/tests/fixtures/acp/methods");
    let frames = |name: &str| -> Result<Vec<Value>, Box<dyn Error>> {
        let text = std::fs::read_to_string(dir.join(name))?;
        Ok(text
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<_, _>>()?)
    };
    let settle = frames("settle-v1.jsonl")?;
    for params in settle.iter().filter_map(|frame| frame.get("params")) {
        let typed: SettleParams = serde_json::from_value(params.clone())?;
        assert_eq!(&serde_json::to_value(typed)?, params);
    }
    // An answer names a clash of the pieces before it, unless they moved on.
    let mut pieces = Vec::new();
    for frame in &settle {
        if let Some(result) = frame.get("result") {
            pieces = serde_json::from_value::<SettleResult>(result.clone())?.pieces;
        } else if let SettleAsk::Pick { id, .. } =
            serde_json::from_value::<SettleParams>(frame["params"].clone())?.ask
        {
            let named = id == WHOLE || frame["id"] == "gone";
            assert!(named || place(&pieces, &id).is_some(), "{id}");
        }
    }
    let mut open = Vec::new();
    for result in settle.iter().filter_map(|frame| frame.get("result")) {
        let result: SettleResult = serde_json::from_value(result.clone())?;
        open.push(left(&result.pieces));
        if !result.pieces.is_empty() {
            let text = text_of(&result.pieces);
            assert_eq!(yi_types::draft::hash(text.as_bytes()), result.hash);
        }
    }
    assert_eq!(open, [2, 1, 0, 0, 0, 0, 2, 1, 0]);
    for params in frames("bring-v1.jsonl")?
        .iter()
        .filter_map(|f| f.get("params"))
    {
        let typed: BringParams = serde_json::from_value(params.clone())?;
        assert_eq!(&serde_json::to_value(typed)?, params);
    }
    let merge = frames("merge-v1.jsonl")?;
    for params in merge.iter().filter_map(|frame| frame.get("params")) {
        let typed: MergeParams = serde_json::from_value(params.clone())?;
        let mut typed = serde_json::to_value(typed)?;
        typed["sessionId"] = params["sessionId"].clone();
        assert_eq!(&typed, params);
    }
    let results = merge.iter().filter_map(|frame| frame.get("result"));
    let results = results.map(|result| {
        let typed: MergeResult = serde_json::from_value(result.clone())?;
        assert_eq!(&serde_json::to_value(&typed)?, result);
        Ok(typed)
    });
    let results: Vec<MergeResult> = results.collect::<Result<_, serde_json::Error>>()?;
    assert_eq!(results[0].clashes, ["src/limit.rs"]);
    assert!(results[1].said.is_some() && results[2].running);
    Ok(())
}

/// Dies with a `_yi/history` ask renamed, or a row losing a key a newer host sent: an app of one
/// version lists the past a host of another recorded.
#[test]
fn a_recorded_timeline_reads_and_writes_as_its_types_do() -> Result<(), Box<dyn Error>> {
    let dir = crate::workspace_root()?.join("crates/types/tests/fixtures/acp/methods");
    let mut asks = 0_usize;
    let recorded = ["history-v1.jsonl", "history-renamed-v1.jsonl"];
    let recorded = recorded.map(|name| std::fs::read_to_string(dir.join(name)));
    let recorded = recorded.into_iter().collect::<Result<String, _>>()?;
    for line in recorded.lines() {
        let frame: Value = serde_json::from_str(line)?;
        if let Some(params) = frame.get("params") {
            let typed: HistoryParams = serde_json::from_value(params.clone())?;
            assert_eq!(&serde_json::to_value(typed)?, params);
            asks = asks.saturating_add(1);
        }
        if let Some(rows) = frame["result"].get("rows").and_then(Value::as_array) {
            for row in rows {
                let mut newer = row.clone();
                newer["kind"] = Value::from("teleport");
                newer["zzNewer"] = serde_json::json!([1.5, null]);
                assert_eq!(through::<HistoryRow>(row)?["kind"], row["kind"]);
                let read: HistoryRow = serde_json::from_value(newer.clone())?;
                assert_eq!(serde_json::to_value(read)?, newer);
            }
        }
    }
    let typed: [(&str, Through); 3] = [
        ("history-v1.jsonl", through::<HistoryResult>),
        ("history-renamed-v1.jsonl", through::<HistoryResult>),
        ("why-v2.jsonl", through::<AcpWhyResult>),
    ];
    assert_eq!((asks, checked(&dir, typed.into_iter())?), (12, 13));
    Ok(())
}

/// Dies with a `_yi/lsp` question renamed: an app of one version asks a host of another. Recorded
/// from `yi acp` and rust-analyzer over a folder nobody had trusted.
#[test]
fn a_recorded_lsp_request_is_what_its_params_type_writes() -> Result<(), Box<dyn Error>> {
    let dir = crate::workspace_root()?.join("crates/types/tests/fixtures/acp/methods");
    let mut asks = 0_usize;
    let read = |name: &str| std::fs::read_to_string(dir.join(name));
    for line in [read("lsp-v1.jsonl")?, read("lsp-v3.jsonl")?]
        .concat()
        .lines()
    {
        let frame: Value = serde_json::from_str(line)?;
        let Some(params) = frame.get("params") else {
            continue;
        };
        let typed: AcpLspParams = serde_json::from_value(params.clone())?;
        assert!(typed.extra.is_empty(), "a key no field names: {params}");
        assert_eq!(&serde_json::to_value(typed)?, params);
        asks = asks.saturating_add(1);
    }
    assert_eq!(asks, 18);
    Ok(())
}

/// Dies with a search field or an edit's key renamed: the apps write these requests.
#[test]
fn a_recorded_search_or_edits_request_is_what_its_params_type_writes() -> Result<(), Box<dyn Error>>
{
    let dir = crate::workspace_root()?.join("crates/types/tests/fixtures/acp/methods");
    let edits: Through = |params| {
        let typed: EditsParams = serde_json::from_value(params.clone())?;
        Ok(serde_json::to_value(typed)?)
    };
    let typed: [(&str, Through); 3] = [
        ("search-v1.jsonl", |params| {
            let typed: SearchParams = serde_json::from_value(params.clone())?;
            Ok(serde_json::to_value(typed)?)
        }),
        ("edits-v1.jsonl", edits),
        ("edits-v2.jsonl", edits),
    ];
    let mut asks = 0_usize;
    for (name, through) in typed {
        for line in std::fs::read_to_string(dir.join(name))?.lines() {
            let frame: Value = serde_json::from_str(line)?;
            if let Some(params) = frame.get("params") {
                assert_eq!(&through(params)?, params);
                asks = asks.saturating_add(1);
            }
        }
    }
    assert_eq!(asks, 9);
    Ok(())
}

/// Dies with a commit verb's key renamed on either side: an app of one version ticks, commits and
/// pushes through a host of another by these names.
#[test]
fn a_recorded_commit_exchange_is_what_its_types_write() -> Result<(), Box<dyn Error>> {
    use yi_types::commit::{
        CHANGES_METHOD, COMMIT_MESSAGE_METHOD, COMMIT_METHOD, COMMIT_STOP_METHOD, ChangesParams,
        ChangesResult, CommitParams, CommitResult, PUSH_METHOD, PushParams,
    };
    use yi_types::lane::{REVERT_HUNK_METHOD, RevertHunkParams};
    let path = "crates/types/tests/fixtures/acp/methods/commit-v1.jsonl";
    let text = std::fs::read_to_string(crate::workspace_root()?.join(path))?;
    let mut lines = text.lines();
    let mut asked = std::collections::BTreeMap::<String, usize>::new();
    while let (Some(request), Some(answer)) = (lines.next(), lines.next()) {
        let request: Value = serde_json::from_str(request)?;
        let answer: Value = serde_json::from_str(answer)?;
        assert_eq!(request["id"], answer["id"]);
        let method = request["method"].as_str().ok_or("no method")?;
        let (params, result): (Through, Through) = match method {
            CHANGES_METHOD => (through::<ChangesParams>, through::<ChangesResult>),
            COMMIT_METHOD => (through::<CommitParams>, through::<CommitResult>),
            PUSH_METHOD => (through::<PushParams>, through::<CommitResult>),
            COMMIT_STOP_METHOD => (through::<PushParams>, through::<AcpEmptyResult>),
            COMMIT_MESSAGE_METHOD => {
                assert!(answer["result"]["text"].is_string(), "{answer}");
                continue;
            }
            REVERT_HUNK_METHOD => {
                let typed: RevertHunkParams = serde_json::from_value(request["params"].clone())?;
                assert!(typed.id.is_some() && typed.hunk.is_empty());
                continue;
            }
            other => return Err(format!("{other} is not a commit verb").into()),
        };
        assert_eq!(
            params(&request["params"])?,
            newer(&request["params"]),
            "{method}"
        );
        assert_eq!(
            result(&answer["result"])?,
            newer(&answer["result"]),
            "{method}"
        );
        // A key its type no longer names still comes back, through the extra map: none may be there.
        let (params, body) = (request["params"].clone(), answer["result"].clone());
        let strays: Vec<String> = match method {
            CHANGES_METHOD => {
                let body: ChangesResult = serde_json::from_value(body)?;
                let files = body.files.into_iter().map(|file| file.extra);
                let run = body.running.map(|run| run.extra);
                let push = body.push.map(|push| push.extra);
                let own = serde_json::from_value::<ChangesParams>(params)?.extra;
                let all = files.chain(run).chain(push).chain([body.extra, own]);
                all.flatten().map(|(key, _)| key).collect()
            }
            COMMIT_METHOD | PUSH_METHOD => {
                let body = serde_json::from_value::<CommitResult>(body)?.extra;
                let own = serde_json::from_value::<CommitParams>(params)?.extra;
                body.into_iter().chain(own).map(|(key, _)| key).collect()
            }
            _ => Vec::new(),
        };
        assert!(strays.iter().all(|key| key == "sessionId"), "{strays:?}");
        *asked.entry(method.to_owned()).or_default() += 1;
    }
    let asked: Vec<(&str, usize)> = asked.iter().map(|(at, n)| (at.as_str(), *n)).collect();
    let want = [
        (CHANGES_METHOD, 4),
        (COMMIT_METHOD, 3),
        (COMMIT_STOP_METHOD, 1),
        (PUSH_METHOD, 1),
    ];
    assert_eq!(asked, want);
    Ok(())
}

/// Dies the same way on a daemon result, `yi serve`'s fixtures/acp/daemon.
#[test]
fn every_recorded_daemon_result_keeps_its_body_and_a_newer_key() -> Result<(), Box<dyn Error>> {
    let dir = crate::workspace_root()?.join("crates/types/tests/fixtures/acp/daemon");
    let typed: [(&str, Through); 6] = [
        ("session-list-v1.jsonl", through::<AcpDaemonSessionList>),
        ("pin-v1.jsonl", through::<AcpPinResult>),
        ("settings-v1.jsonl", through::<AcpSettingsResult>),
        (
            "worker-replace-cli-v1.jsonl",
            through::<AcpWorkerReplaceResult>,
        ),
        ("seen-v1.jsonl", through::<AcpEmptyResult>),
        ("shutdown-v1.jsonl", through::<AcpEmptyResult>),
    ];
    assert_eq!(checked(&dir, typed.into_iter())?, 8);
    Ok(())
}

fn checked(
    dir: &std::path::Path,
    typed: impl Iterator<Item = (&'static str, Through)>,
) -> Result<usize, Box<dyn Error>> {
    let mut checked = 0_usize;
    for (name, through) in typed {
        for line in std::fs::read_to_string(dir.join(name))?.lines() {
            let frame: Value = serde_json::from_str(line)?;
            let Some(result) = frame.get("result") else {
                continue;
            };
            if result.get("plan").is_some_and(Value::is_string) {
                continue;
            }
            assert_eq!(through(result)?, newer(result), "{name}");
            checked = checked.saturating_add(1);
        }
    }
    Ok(checked)
}

/// Dies with a `_yi/host` verb's reply losing a key, a null, or a newer key through its shape
/// (fixtures/acp/host, recorded from `yi acp` on the faux model; v2 adds the child and mail verbs).
#[test]
fn every_recorded_host_reply_keeps_its_body_and_a_newer_key() -> Result<(), Box<dyn Error>> {
    assert_eq!(host_replies("host-v1.jsonl")?, 7);
    assert_eq!(host_replies("host-v2.jsonl")?, 17);
    assert_eq!(host_replies("host-v3.jsonl")?, 28);
    assert_eq!(host_replies("host-v4.jsonl")?, 35);
    assert_eq!(host_replies("host-v5.jsonl")?, 39);
    assert_eq!(host_replies("host-v6.jsonl")?, 40);
    assert_eq!(host_replies("host-v7.jsonl")?, 46);
    assert_eq!(host_replies("host-v8.jsonl")?, 46);
    assert_eq!(host_replies("host-v9.jsonl")?, 59);
    assert_eq!(host_replies("host-v10.jsonl")?, 61);
    assert_eq!(host_replies("host-v11.jsonl")?, 67);
    assert_eq!(host_replies("host-v12.jsonl")?, 67);
    assert_eq!(host_replies("watch-v1.jsonl")?, 7);
    Ok(())
}

fn host_replies(file: &str) -> Result<usize, Box<dyn Error>> {
    use yi_types::host_verb::{
        HostAgents, HostDeleteReply, HostExtendReply, HostInterruptReply, HostModels, HostReceipts,
        HostReceiveReply, HostRequestReply, HostResultReply, HostRevokeReply, HostSpawnReply,
        HostStatusReply, HostSubagents, HostWaitReply,
    };
    use yi_types::host_verb::{
        HostCompactStatus, HostHeartbeat, HostHeartbeatDeleted, HostHeartbeats, HostPlanReply,
        HostWatchCancelled, HostWatcher, HostWatchers,
    };
    use yi_types::host_verb::{
        HostDone, HostMemoryForgot, HostMemoryHits, HostMemoryNote, HostMemorySaved, HostTreeDiff,
        HostTreeDiscard, HostTreeFork, HostTreeHead, HostTreeLog, HostTreeMerge,
    };
    use yi_types::host_verb::{
        HostTreeCheck, HostWatchCheck, HostWorktreeDiscard, HostWorktreeMerge,
    };
    let path = crate::workspace_root()?
        .join("crates/types/tests/fixtures/acp/host")
        .join(file);
    let text = std::fs::read_to_string(path)?;
    let lines: Vec<&str> = text.lines().collect();
    let mut checked = 0_usize;
    for pair in lines.chunks(2) {
        let [request, reply] = pair else {
            return Err("a request without its reply".into());
        };
        let request: Value = serde_json::from_str(request)?;
        let Some(result) = serde_json::from_str::<Value>(reply)?.get("result").cloned() else {
            continue;
        };
        let through: Through = match request["params"]["verb"].as_str() {
            Some("rlm.run" | "rlm.service") => through::<HostSpawnReply>,
            Some("rlm.wait") => through::<HostWaitReply>,
            Some("rlm.status") => through::<HostStatusReply>,
            Some("rlm.list_subagents") => through::<HostSubagents>,
            Some("rlm.result") => through::<HostResultReply>,
            Some("rlm.interrupt") => through::<HostInterruptReply>,
            Some("rlm.delete_subagent") => through::<HostDeleteReply>,
            Some("rlm.revoke") => through::<HostRevokeReply>,
            Some("rlm.extend") => through::<HostExtendReply>,
            Some("rlm.find_models") => through::<HostModels>,
            Some("agent_message.send") => through::<HostReceipts>,
            Some("agent_message.request") => through::<HostRequestReply>,
            Some("agent_message.list_agents") => through::<HostAgents>,
            Some("rlm.receive") => through::<HostReceiveReply>,
            Some("tree.fork") => through::<HostTreeFork>,
            Some("tree.start" | "tree.rewind") => through::<HostDone>,
            Some("tree.head") => through::<HostTreeHead>,
            Some("tree.log") => through::<HostTreeLog>,
            Some("tree.diff") => through::<HostTreeDiff>,
            Some("tree.merge") => through::<HostTreeMerge>,
            Some("tree.discard") => through::<HostTreeDiscard>,
            Some("memory.save") => through::<HostMemorySaved>,
            Some("memory.read") => through::<HostMemoryNote>,
            Some("memory.forget") => through::<HostMemoryForgot>,
            Some("memory.search") => through::<HostMemoryHits>,
            Some("rlm_watch.list") => through::<HostWatchers>,
            Some("rlm_watch.show" | "rlm_watch.create") => through::<HostWatcher>,
            Some("rlm_watch.check") => through::<HostWatchCheck>,
            Some("tree.check") => through::<HostTreeCheck>,
            Some("rlm_watch.cancel") => through::<HostWatchCancelled>,
            Some("rlm_heartbeat.list") => through::<HostHeartbeats>,
            Some("rlm_heartbeat.update" | "rlm_heartbeat.create") => through::<HostHeartbeat>,
            Some("rlm_heartbeat.delete") => through::<HostHeartbeatDeleted>,
            Some("goal.get" | "goal.create" | "goal.update") => through::<yi_types::goal::Goal>,
            Some("plan.op") => through::<HostPlanReply>,
            Some("compact.status") => through::<HostCompactStatus>,
            Some("rlm.merge_worktree") => through::<HostWorktreeMerge>,
            Some("rlm.discard_worktree") => through::<HostWorktreeDiscard>,
            other => return Err(format!("no shape for {other:?}").into()),
        };
        let mut expected = result.clone();
        if let Some(object) = expected.as_object_mut() {
            object.insert("zzNewer".to_owned(), serde_json::json!([1.5, null]));
        }
        assert_eq!(through(&result)?, expected, "{request}");
        checked = checked.saturating_add(1);
    }
    Ok(checked)
}

/// Dies with the turn record or the new request fields renamed, a null `answer` folded into an
/// absent one, or a newer key dropped (fixtures/acp/turn, recorded from the worker; the gap
/// line is built from a recorded one, since no run can force the update stream to lag).
#[test]
fn every_recorded_turn_record_and_request_keeps_its_body() -> Result<(), Box<dyn Error>> {
    let dir = crate::workspace_root()?.join("crates/types/tests/fixtures/acp/turn");
    let mut kinds = Vec::new();
    let recorded = std::fs::read_to_string(dir.join("idle-v1.jsonl"))?;
    let gap = std::fs::read_to_string(dir.join("idle-gap-v1.jsonl"))?;
    for line in recorded.lines().chain(gap.lines()) {
        let frame: Value = serde_json::from_str(line)?;
        let turn = &frame["params"]["update"]["_meta"]["yi"]["turn"];
        let typed: yi_types::acp_update::AcpTurn = serde_json::from_value(turn.clone())?;
        assert_eq!(serde_json::to_string(&typed)?, serde_json::to_string(turn)?);
        assert_eq!(through::<yi_types::acp_update::AcpTurn>(turn)?, newer(turn));
        kinds.push(typed.kind);
    }
    assert_eq!(kinds.len(), 6);
    let gap: Value = serde_json::from_str(gap.trim())?;
    let typed: yi_types::acp_update::AcpTurn =
        serde_json::from_value(gap["params"]["update"]["_meta"]["yi"]["turn"].clone())?;
    assert_eq!(typed.events_dropped, Some(7));
    let null: yi_types::acp_update::AcpTurn = serde_json::from_value(serde_json::json!({
        "end": "stop", "kind": "stop", "usage": serde_json::to_value(yi_types::message::Usage::zero())?,
        "answer": null}))?;
    assert_eq!(null.answer, Some(Value::Null));
    for line in std::fs::read_to_string(dir.join("requests-v1.jsonl"))?.lines() {
        let frame: Value = serde_json::from_str(line)?;
        let asked: yi_types::acp_method::AcpSessionParams =
            yi_types::acp_method::parse_params(&frame["params"]);
        let yi = &frame["params"]["_meta"]["yi"];
        assert_eq!(asked.meta.yi.turns, yi["turns"] == true);
        assert_eq!(asked.meta.yi.schema, yi.get("schema").cloned());
    }
    Ok(())
}

/// Dies when a record's `leftovers` loses a byte or a field on a round trip, or an older record
/// without the field stops decoding (recorded from `yi acp` with a child parked on its `bash`).
#[test]
fn a_recorded_turn_record_keeps_what_it_left_running() -> Result<(), Box<dyn Error>> {
    let dir = crate::workspace_root()?.join("crates/types/tests/fixtures/acp/turn");
    let line = std::fs::read_to_string(dir.join("idle-leftovers-v1.jsonl"))?;
    let frame: Value = serde_json::from_str(line.trim())?;
    let turn = &frame["params"]["update"]["_meta"]["yi"]["turn"];
    let typed: yi_types::acp_update::AcpTurn = serde_json::from_value(turn.clone())?;
    assert_eq!(serde_json::to_string(&typed)?, serde_json::to_string(turn)?);
    let left: Vec<_> = typed
        .leftovers
        .iter()
        .map(|row| (row.session_name.as_str(), row.status.as_str()))
        .collect();
    assert_eq!(left, [("b", "running")]);
    let older = std::fs::read_to_string(dir.join("idle-v1.jsonl"))?;
    let older: Value = serde_json::from_str(older.lines().next().unwrap_or_default())?;
    let older: yi_types::acp_update::AcpTurn =
        serde_json::from_value(older["params"]["update"]["_meta"]["yi"]["turn"].clone())?;
    assert!(older.leftovers.is_empty());
    Ok(())
}

/// Dies with one malformed `check` resetting the whole `_meta.yi`: a null dropped the prompt's
/// schema and a session's turns (hand-written frames beside the recorded requests-v1).
#[test]
fn a_malformed_check_leaves_every_other_meta_word_standing() -> Result<(), Box<dyn Error>> {
    let dir = crate::workspace_root()?.join("crates/types/tests/fixtures/acp/turn");
    let mut kept = Vec::new();
    for line in std::fs::read_to_string(dir.join("requests-check-v1.jsonl"))?.lines() {
        let frame: Value = serde_json::from_str(line)?;
        let asked: yi_types::acp_method::AcpSessionParams =
            yi_types::acp_method::parse_params(&frame["params"]);
        let yi = asked.meta.yi;
        kept.push((
            yi.turns || yi.schema.is_some(),
            yi.shows || yi.schema.is_some(),
            yi.check,
        ));
    }
    let none = || (true, true, Vec::<String>::new());
    let last = (true, true, vec!["cargo test".to_owned()]);
    assert_eq!(kept, [none(), none(), none(), none(), last]);
    let new: Value = serde_json::from_str(
        std::fs::read_to_string(dir.join("requests-check-v1.jsonl"))?
            .lines()
            .next()
            .unwrap_or_default(),
    )?;
    let asked: yi_types::acp_method::AcpSessionParams =
        yi_types::acp_method::parse_params(&new["params"]);
    assert!(!asked.meta.yi.replay_updates, "{asked:?}");
    Ok(())
}

/// Dies when a checked prompt's record loses a byte or how its loop ended, or an older record
/// stops decoding (recorded from `yi acp`: one loop green after a re-prompt, one at its cap).
#[test]
fn a_recorded_check_record_keeps_how_its_loop_ended() -> Result<(), Box<dyn Error>> {
    let dir = crate::workspace_root()?.join("crates/types/tests/fixtures/acp/turn");
    let mut ended = Vec::new();
    for line in std::fs::read_to_string(dir.join("idle-check-v1.jsonl"))?.lines() {
        let frame: Value = serde_json::from_str(line)?;
        let turn = &frame["params"]["update"]["_meta"]["yi"]["turn"];
        let typed: yi_types::acp_update::AcpTurn = serde_json::from_value(turn.clone())?;
        assert_eq!(serde_json::to_string(&typed)?, serde_json::to_string(turn)?);
        assert_eq!(through::<yi_types::acp_update::AcpTurn>(turn)?, newer(turn));
        let check = typed.check.ok_or("no check")?;
        ended.push((
            check.kind,
            check.reds,
            check.reprompts,
            check.cap,
            check.cut.is_some(),
        ));
    }
    let (green, cap) = (
        yi_types::ask_close::CheckKind::Green,
        yi_types::ask_close::CheckKind::Cap,
    );
    assert_eq!(
        ended,
        [(green, 1, 1, Some(3), false), (cap, 4, 3, Some(3), true)]
    );
    let older = std::fs::read_to_string(dir.join("idle-v1.jsonl"))?;
    let older: Value = serde_json::from_str(older.lines().next().unwrap_or_default())?;
    let older: yi_types::acp_update::AcpTurn =
        serde_json::from_value(older["params"]["update"]["_meta"]["yi"]["turn"].clone())?;
    assert_eq!(older.check, None);
    Ok(())
}

fn newer(value: &Value) -> Value {
    let mut value = value.clone();
    if let Some(object) = value.as_object_mut() {
        object.insert("zzNewer".to_owned(), serde_json::json!([1.5, null]));
    }
    value
}

/// Dies with a `_yi/page` key renamed or dropped (the phone draws nothing), an input a phone
/// sends read as another, or a newer client's input kind failing the whole request.
#[test]
fn a_recorded_page_note_and_a_phones_inputs_read_as_their_types() -> Result<(), Box<dyn Error>> {
    use yi_types::acp_page::{AcpPageInputParams, AcpPageNote, AcpPageOpenParams, PageInput};
    let dir = crate::workspace_root()?.join("crates/types/tests/fixtures/acp");
    let text = std::fs::read_to_string(dir.join("page/page-v1.jsonl"))?;
    let frames = text.lines().map(serde_json::from_str::<Value>);
    let frames = frames.collect::<Result<Vec<_>, _>>()?;
    let of = |method: &str| -> Vec<Value> {
        let named = frames.iter().filter(|frame| frame["method"] == method);
        named.map(|frame| frame["params"].clone()).collect()
    };
    let notes = of("_yi/page");
    assert_eq!(notes.len(), 2);
    for note in &notes {
        let mut newer = note.clone();
        newer["zzNewer"] = serde_json::json!([1.5, null]);
        assert_eq!(through::<AcpPageNote>(note)?, newer);
    }
    let frame: AcpPageNote = serde_json::from_value(notes.first().cloned().unwrap_or_default())?;
    assert_eq!(
        (frame.seq, frame.page, frame.session_id.as_str()),
        (Some(1), 1, "s1")
    );
    assert!(
        frame
            .data
            .is_some_and(|data| data.starts_with("iVBORw0KGgo"))
    );
    let open: AcpPageOpenParams =
        serde_json::from_value(of("_yi/page_open").into_iter().next().unwrap_or_default())?;
    assert_eq!(open.url.as_deref(), Some("http://127.0.0.1:3000/"));
    assert_eq!(
        (open.page, open.width, open.height, open.peer),
        (1, Some(390), Some(700), None)
    );
    let inputs = of("_yi/page_input")
        .into_iter()
        .map(serde_json::from_value::<AcpPageInputParams>);
    let inputs = inputs.collect::<Result<Vec<_>, _>>()?;
    let said: Vec<_> = inputs
        .iter()
        .map(|ask| (ask.seen, ask.input.clone()))
        .collect();
    let scroll = PageInput::Scroll {
        x: 195,
        y: 46,
        dx: 0,
        dy: 120,
    };
    let expected = [
        (Some(1), None),
        (None, Some(PageInput::Tap { x: 195, y: 46 })),
        (None, Some(scroll)),
        (None, Some(PageInput::Other)),
        (None, None),
    ];
    assert_eq!(said, expected);
    Ok(())
}

/// Dies with a pick's question or its answer renamed on either side: the phone then never learns
/// what it pressed. The answer is the pinned page engine's own, as its journey printed it.
#[test]
fn a_recorded_pick_is_what_its_types_write() -> Result<(), Box<dyn Error>> {
    use yi_types::acp_page::{AcpPageInputParams, AcpPageNote, PageInput};
    let dir = crate::workspace_root()?.join("crates/types/tests/fixtures/acp");
    let text = std::fs::read_to_string(dir.join("page/page-v2.jsonl"))?;
    let frames = text.lines().map(serde_json::from_str::<Value>);
    let frames = frames.collect::<Result<Vec<_>, _>>()?;
    let [ask, found, gone] = frames.as_slice() else {
        return Err("three frames".into());
    };
    let asked: AcpPageInputParams = serde_json::from_value(ask["params"].clone())?;
    let Some(PageInput::Ask { id: 1, args }) = &asked.input else {
        return Err(format!("read as {:?}", asked.input).into());
    };
    assert_eq!(args.get("op"), Some(&Value::from("at")));
    assert_eq!(serde_json::to_value(&asked)?, ask["params"]);
    for (frame, id, answered) in [(found, 1, true), (gone, 2, false)] {
        let note: AcpPageNote = serde_json::from_value(frame["params"].clone())?;
        assert_eq!(serde_json::to_value(&note)?, frame["params"]);
        let answer = note.answer.ok_or("no answer")?;
        assert_eq!((answer.id, answer.result.is_some()), (id, answered));
        assert_eq!(answer.error.is_some(), !answered);
    }
    Ok(())
}

/// Dies with a `_yi/pty_*` key renamed on either side of a far terminal: each recorded request
/// is what [`AcpPtyParams`] writes, each open's result and each output frame keeps its body.
#[test]
fn the_recorded_terminal_verbs_are_what_their_types_write() -> Result<(), Box<dyn Error>> {
    use yi_types::acp_pty::{AcpPtyOutput, AcpPtyParams, AcpPtyResult, PTY_METHOD};
    let dir = crate::workspace_root()?.join("crates/types/tests/fixtures/acp/pty");
    let (mut asked, mut opened, mut output) = (0, 0, 0);
    for line in std::fs::read_to_string(dir.join("pty-v2.jsonl"))?.lines() {
        let frame: Value = serde_json::from_str(line)?;
        let params = frame["params"].clone();
        if frame["method"] == PTY_METHOD {
            let typed: AcpPtyOutput = serde_json::from_value(params.clone())?;
            assert!(typed.extra.is_empty(), "a key no field names: {params}");
            assert_eq!(serde_json::to_value(typed)?, params);
            output += 1;
        } else if frame.get("method").is_some() {
            let typed: AcpPtyParams = serde_json::from_value(params.clone())?;
            assert!(typed.extra.is_empty(), "a key no field names: {params}");
            assert_eq!(serde_json::to_value(typed)?, params);
            asked += 1;
        } else if frame["result"].get("terminalId").is_some() {
            let mut expected = frame["result"].clone();
            expected["zzNewer"] = serde_json::json!([1.5, null]);
            assert_eq!(through::<AcpPtyResult>(&frame["result"])?, expected);
            opened += 1;
        }
    }
    assert_eq!((asked, opened, output), (9, 3, 6));
    Ok(())
}

/// Dies with a shared feed's key renamed or dropped (a phone's Language servers stays empty), the
/// daemon's cut lost on the way, or a newer key failing the whole set.
#[test]
fn a_recorded_shared_feed_reads_as_its_type_with_its_cut() -> Result<(), Box<dyn Error>> {
    use yi_types::acp_feed::{AcpFeed, FEED_GET_METHOD, FEED_METHOD, FEED_PUT_METHOD};
    let dir = crate::workspace_root()?.join("crates/types/tests/fixtures/acp");
    let text = std::fs::read_to_string(dir.join("feed/feed-v1.jsonl"))?;
    let frames = text.lines().map(serde_json::from_str::<Value>);
    let frames = frames.collect::<Result<Vec<_>, _>>()?;
    let methods: Vec<_> = frames
        .iter()
        .filter_map(|frame| frame["method"].as_str())
        .collect();
    assert_eq!(methods, [FEED_PUT_METHOD, FEED_METHOD, FEED_GET_METHOD]);
    let sets = frames
        .iter()
        .map(|frame| frame.get("params").or(frame.get("result")));
    for set in sets.flatten() {
        let mut newer = set.clone();
        newer["zzNewer"] = serde_json::json!([1.5, null]);
        assert_eq!(through::<AcpFeed>(set)?, newer);
    }
    let answer = frames
        .last()
        .map(|frame| frame["result"].clone())
        .unwrap_or_default();
    let answer: AcpFeed = serde_json::from_value(answer)?;
    assert_eq!((answer.feed.as_str(), answer.rows.len()), ("lsp", 1));
    assert!(
        answer
            .cut
            .is_some_and(|cut| cut.starts_with("[… 500 of 501 rows"))
    );
    Ok(())
}
