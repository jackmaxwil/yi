//! The `_yi/*` method requests a client sent and the replies `yi acp` wrote at e90d332b6, recorded
//! on a faux-model run (crates/types/tests/fixtures/acp/methods), against the worker's own code.
use std::error::Error;

use serde_json::{Value, json};
use yi_acp::method::{self, parse};
use yi_types::acp_app::{
    AcpQuotaParams, AcpQuotaResult, AcpSecretParams, AcpSecretResult, AcpSkill, AcpSkillsParams,
    AcpSkillsResult,
};
use yi_types::acp_method::{
    AcpChildAnswerParams, AcpChildParams, AcpGoalParams, AcpHeartbeatParams,
    AcpKernelExecuteParams, AcpPlanParams, AcpPlanResult, AcpRewindParams, AcpRewindResult,
    AcpRewriteParams, AcpRewriteResult, AcpSessionList, AcpSessionParams, AcpSlashParams,
    AcpSteerParams, AcpTextResult, AcpTodoResult, AcpTrackedParams, AcpTrackedResult, AcpWhyParams,
    AcpWhyResult,
};
use yi_types::acp_method::{
    AcpDaemonSessionList, AcpOpenParams, AcpPendingParams, AcpPinParams, AcpPinResult,
    AcpSeenParams, AcpSetDefaultParams, AcpSettingsResult, AcpWorkerReplaceParams,
    AcpWorkerReplaceResult,
};

type TestResult = Result<(), Box<dyn Error>>;
type Build = dyn Fn(&Value, &str) -> Result<Option<Value>, Box<dyn Error>>;

/// Each recorded request beside its reply, as the frames were written; `daemon/` names a file of
/// the daemon's, recorded from `yi serve` in the same run.
fn pairs(name: &str) -> Result<Vec<(Value, String)>, Box<dyn Error>> {
    let fixtures =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../types/tests/fixtures/acp");
    let path = match name.split_once('/') {
        Some((dir, name)) => fixtures.join(dir).join(name),
        None => fixtures.join("methods").join(name),
    };
    let text = std::fs::read_to_string(path)?;
    let lines: Vec<&str> = text.lines().collect();
    let mut pairs = Vec::new();
    for pair in lines.chunks(2) {
        let [request, reply] = pair else {
            return Err(format!("{name}: a request without its reply").into());
        };
        pairs.push((serde_json::from_str(request)?, (*reply).to_owned()));
    }
    Ok(pairs)
}

/// The bytes after `"result":` in a reply frame, or `None` for an error reply.
fn result_bytes(reply: &str) -> Option<&str> {
    let start = reply.find("\"result\":")?.saturating_add(9);
    reply.get(start..reply.len().saturating_sub(1))
}

/// What the daemon's old frame lookups read: a string field, `None` when absent or not a string.
fn some(params: &Value, key: &str) -> Option<String> {
    params.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// What the old handlers read: a string field, `""` when absent or not a string.
fn old_text<'a>(params: &'a Value, key: &str) -> &'a str {
    params.get(key).and_then(Value::as_str).unwrap_or("")
}

macro_rules! result {
    ($ty:ty, $reply:expr) => {
        result_bytes($reply)
            .map(serde_json::from_str::<$ty>)
            .transpose()?
            .map(|typed| (typed, ()))
    };
}

/// Dies with a recorded reply's bytes drifting: a key renamed or reordered, a null dropped, `cap`
/// miscomputed, a param read differently. Other values come from the record; live tests own them.
fn check(name: &str, build: &Build) -> TestResult {
    let mut built = 0_usize;
    for (request, reply) in pairs(name)? {
        if let Some(value) = build(&request["params"], &reply)? {
            let bytes = result_bytes(&reply).ok_or("an error reply was rebuilt")?;
            assert_eq!(serde_json::to_string(&value)?, bytes, "{name}");
            built = built.saturating_add(1);
        }
    }
    assert!(built > 0, "{name}: no reply rebuilt");
    Ok(())
}

#[test]
fn every_recorded_reply_is_what_the_worker_writes() -> TestResult {
    check("steer-v1.jsonl", &|params, reply| {
        let steer: AcpSteerParams = parse(params);
        assert_eq!(steer.text, old_text(params, "text"));
        Ok(result_bytes(reply).map(|_| method::empty()))
    })?;
    check("rewind-v1.jsonl", &|params, reply| {
        let asked: AcpRewindParams = parse(params);
        assert_eq!(asked.entry_id, old_text(params, "entryId"));
        assert_eq!(
            asked.files,
            params.get("files").and_then(Value::as_bool) == Some(true)
        );
        Ok(result!(AcpRewindResult, reply)
            .map(|(r, _)| method::rewind(r.leaf_id, r.unsent, r.summarizing, r.restored)))
    })?;
    check("todo-v1.jsonl", &|_, reply| {
        Ok(result!(AcpTodoResult, reply).map(|(r, _)| method::todo(r.list)))
    })?;
    check("plan-v1.jsonl", &|params, reply| {
        let asked: AcpPlanParams = parse(params);
        assert_eq!(asked.action, old_text(params, "action"));
        if asked.action == "submit" {
            return Ok(None);
        }
        Ok(result!(AcpPlanResult, reply).map(|(r, _)| method::plan(r.plan, r.subplans)))
    })?;
    check("child-answer-v1.jsonl", &|params, reply| {
        let asked: AcpChildAnswerParams = parse(params);
        for (got, key) in [
            (&asked.child_id, "childId"),
            (&asked.question_id, "questionId"),
            (&asked.text, "text"),
        ] {
            assert_eq!(got, old_text(params, key));
        }
        Ok(result!(AcpTextResult, reply).map(|(r, _)| method::text(r.text)))
    })?;
    for name in ["child-replay-v1.jsonl", "child-abort-v1.jsonl"] {
        for (request, _) in pairs(name)? {
            let params = &request["params"];
            assert_eq!(
                parse::<AcpChildParams>(params).child_id,
                old_text(params, "childId")
            );
        }
    }
    check("child-live-v1.jsonl", &|params, reply| {
        let asked: AcpChildParams = parse(params);
        assert_eq!(asked.child_id, old_text(params, "childId"));
        Ok(result_bytes(reply).map(|_| method::empty()))
    })?;
    check("kernel-execute-v1.jsonl", &|params, reply| {
        let code = yi_acp::cells::cell_code(params);
        let old = old_text(params, "code");
        match (code, result!(Value, reply)) {
            (Ok((code, _)), Some((reply, _))) => {
                assert_eq!(code, old);
                let call_id = reply["callId"].as_str().ok_or("no callId")?.to_owned();
                Ok(Some(method::kernel_execute(call_id)))
            }
            (Err((code, message)), None) => {
                let error = &serde_json::from_str::<Value>(reply)?["error"];
                assert_eq!(
                    (error["code"].as_i64(), error["message"].as_str()),
                    (Some(code), Some(message.as_str()))
                );
                Ok(None)
            }
            other => Err(format!("{other:?}").into()),
        }
    })?;
    check("tracked-v1.jsonl", &|params, reply| {
        let asked: AcpTrackedParams = parse(params);
        assert_eq!(asked.root, old_text(params, "root"));
        let old: Vec<&str> = (params
            .get("paths")
            .and_then(Value::as_array)
            .into_iter()
            .flatten())
        .filter_map(Value::as_str)
        .collect();
        assert_eq!(asked.paths, old);
        Ok(result!(AcpTrackedResult, reply).map(|(r, _)| method::tracked(r.tracked)))
    })?;
    check("why-v1.jsonl", &|params, reply| {
        let asked: AcpWhyParams = parse(params);
        assert_eq!(asked.path, old_text(params, "path"));
        let old: Vec<u32> = (params
            .get("lines")
            .and_then(Value::as_array)
            .into_iter()
            .flatten())
        .filter_map(|line| u32::try_from(line.as_u64()?).ok())
        .collect();
        assert_eq!(asked.lines, old);
        Ok(result!(AcpWhyResult, reply).map(|(r, _)| method::why(r.path, r.answers, r.unasked)))
    })?;
    for name in ["slash-v1.jsonl", "heartbeat-v1.jsonl"] {
        check(name, &|params, reply| {
            assert_eq!(
                parse::<AcpSlashParams>(params).line,
                old_text(params, "line")
            );
            assert_eq!(
                parse::<AcpHeartbeatParams>(params).command,
                old_text(params, "command")
            );
            Ok(result!(AcpTextResult, reply).map(|(r, _)| method::text(r.text)))
        })?;
    }
    check("goal-v1.jsonl", &|params, reply| {
        assert_eq!(
            parse::<AcpGoalParams>(params).action,
            old_text(params, "action")
        );
        Ok(result!(Value, reply).map(|(r, _)| method::goal(r["goal"].clone())))
    })?;
    check("rewrite-v1.jsonl", &|params, reply| {
        let asked: AcpRewriteParams = parse(params);
        assert_eq!(
            asked.draft.as_deref(),
            params.get("draft").and_then(Value::as_str)
        );
        let old = params
            .get("length")
            .cloned()
            .map(serde_json::from_value)
            .and_then(Result::ok);
        assert_eq!(asked.length, old);
        Ok(result!(AcpRewriteResult, reply)
            .map(|(r, _)| method::rewrite(r.text.ok_or(r.reason.unwrap_or_default()))))
    })?;
    check("apps/secret-v1.jsonl", &|params, reply| {
        let asked: AcpSecretParams = parse(params);
        assert_eq!(asked.name, old_text(params, "name"));
        assert_eq!(asked.value.expose(), old_text(params, "value"));
        Ok(result!(AcpSecretResult, reply)
            .map(|(r, _)| method::secret(if r.ok { Ok(r.text) } else { Err(r.text) })))
    })?;
    check("apps/quota-v1.jsonl", &|params, reply| {
        let asked: AcpQuotaParams = parse(params);
        assert_eq!(asked.provider, old_text(params, "provider"));
        Ok(result!(AcpQuotaResult, reply).map(|(r, _)| method::quota(r.sections)))
    })?;
    check("apps/skills-v1.jsonl", &|params, reply| {
        let asked: AcpSkillsParams = parse(params);
        assert_eq!(asked.cwd, old_text(params, "cwd"));
        let named = |skill: AcpSkill| (skill.name, skill.description);
        Ok(result!(AcpSkillsResult, reply)
            .map(|(r, _)| method::skills(r.skills.into_iter().map(named))))
    })?;
    check("session-list-v1.jsonl", &|_, reply| {
        let Some((list, _)) = result!(AcpSessionList, reply) else {
            return Ok(None);
        };
        let cwd = list
            .sessions
            .first()
            .map(|s| s.cwd.clone())
            .unwrap_or_default();
        let attached: Vec<String> = (list.sessions.iter())
            .filter(|s| s.meta.yi.attached)
            .map(|s| s.session_id.clone())
            .collect();
        let listed = list
            .sessions
            .into_iter()
            .map(|s| yi_types::wire::SessionMetadata {
                id: s.session_id,
                created_at: s.meta.yi.created_at,
                parent_session_id: None,
                name: s.title,
            });
        let list = method::session_list(listed.collect(), cwd.as_ref(), |id| {
            attached.iter().any(|live| live == id)
        });
        Ok(Some(method::session_list_reply(list)))
    })?;
    for (name, key) in [
        ("session-new-v1.jsonl", "shows"),
        ("session-resume-v1.jsonl", "replayUpdates"),
    ] {
        for (request, _) in pairs(name)? {
            let params = &request["params"];
            let asked: AcpSessionParams = parse(params);
            let old = params
                .pointer(&format!("/_meta/yi/{key}"))
                .and_then(Value::as_bool);
            assert_eq!(asked.meta.yi.shows, old == Some(true) && key == "shows");
            assert_eq!(
                asked.meta.yi.replay_updates,
                old != Some(false) || key == "shows"
            );
            let replay = params.get("replayFrom").filter(|from| !from.is_null());
            assert_eq!(
                (!asked.replay_from.is_null()).then_some(&asked.replay_from),
                replay
            );
        }
    }
    Ok(())
}

/// Dies with a params type stricter or looser than the handler it replaced: a wrong-typed field
/// must read as absent, a stray key must be ignored, and params that are not an object read empty.
#[test]
fn params_read_as_leniently_as_the_old_handlers() -> TestResult {
    let odd = serde_json::json!({"text": 7, "files": "yes", "paths": ["a", 1, null, "b"],
        "lines": [1, -1, 4294967296_u64, "2", 3.0, 3], "draft": ["x"], "length": "huge", "zz": {},
        "sessionId": "s1", "entryId": "e1"});
    assert_eq!(parse::<AcpSteerParams>(&odd).session_id, "s1");
    assert_eq!(parse::<AcpRewindParams>(&odd).entry_id, "e1");
    assert_eq!(parse::<AcpTrackedParams>(&odd).session_id, "s1");
    assert_eq!(parse::<AcpWhyParams>(&odd).session_id, "s1");
    assert_eq!(parse::<AcpRewriteParams>(&odd).session_id, "s1");
    assert_eq!(parse::<AcpSteerParams>(&odd).text, "");
    assert!(!parse::<AcpRewindParams>(&odd).files);
    assert_eq!(parse::<AcpTrackedParams>(&odd).paths, ["a", "b"]);
    assert_eq!(parse::<AcpWhyParams>(&odd).lines, [1, 3]);
    let rewrite: AcpRewriteParams = parse(&odd);
    assert_eq!((rewrite.draft, rewrite.length), (None, None));
    for params in [
        Value::Null,
        serde_json::json!([1, 2]),
        serde_json::json!("x"),
    ] {
        assert_eq!(
            parse::<AcpChildAnswerParams>(&params),
            AcpChildAnswerParams::default()
        );
        assert!(parse::<AcpSessionParams>(&params).meta.yi.replay_updates);
    }
    for odd_meta in [json!(5), json!({"yi": 5}), json!({"yi": "x"}), json!([])] {
        let params = json!({"sessionId": "s1", "replayFrom": 3, "_meta": odd_meta});
        let asked: AcpSessionParams = parse(&params);
        assert_eq!(
            (asked.session_id.as_str(), asked.replay_from),
            ("s1", json!(3))
        );
        assert!(
            !asked.meta.yi.shows && asked.meta.yi.replay_updates,
            "{params}"
        );
    }
    for replay in [Value::Null, json!("x"), json!(0), json!(true), json!(false)] {
        let params = json!({"_meta": {"yi": {"replayUpdates": replay}}});
        let standard = params
            .pointer("/_meta/yi/replayUpdates")
            .and_then(Value::as_bool);
        let asked: AcpSessionParams = parse(&params);
        assert_eq!(
            asked.meta.yi.replay_updates,
            standard != Some(false),
            "{params}"
        );
    }
    for params in [
        json!({"id": "thinking", "value": null}),
        json!({"id": "thinking"}),
    ] {
        let asked: AcpSetDefaultParams = parse(&params);
        assert_eq!(asked.value, params.get("value").cloned(), "{params}");
    }
    Ok(())
}

/// Dies when a params type gains a field that can refuse an object: `parse` would then read the
/// whole request as empty, where the old lookups read the other fields.
#[test]
fn no_params_type_blanks_a_request_over_one_odd_field() -> TestResult {
    let keys = [
        "sessionId",
        "text",
        "prompt",
        "entryId",
        "files",
        "childId",
        "questionId",
        "action",
        "code",
        "root",
        "paths",
        "path",
        "lines",
        "line",
        "command",
        "draft",
        "length",
        "replayFrom",
        "_meta",
        "pinned",
        "cwd",
        "id",
        "value",
        "name",
        "binary",
    ];
    let odd = [
        Value::Null,
        json!(-1),
        json!(2.5),
        json!("x"),
        json!([1]),
        json!({"yi": 1}),
        json!(true),
    ];
    for value in odd {
        let params = Value::Object(
            keys.iter()
                .map(|key| ((*key).to_owned(), value.clone()))
                .collect(),
        );
        let strict = |name: &str, refused: Result<(), serde_json::Error>| {
            refused.map_err(|error| format!("{name} refused {params}: {error}"))
        };
        macro_rules! reads {
            ($($ty:ty),*) => {$(
                strict(stringify!($ty), serde_json::from_value::<$ty>(params.clone()).map(drop))?;
            )*};
        }
        reads!(
            AcpSteerParams,
            AcpRewindParams,
            AcpChildParams,
            AcpChildAnswerParams,
            AcpPlanParams,
            AcpKernelExecuteParams,
            AcpTrackedParams,
            AcpWhyParams,
            AcpSlashParams,
            AcpHeartbeatParams,
            AcpGoalParams,
            AcpRewriteParams,
            AcpSessionParams,
            AcpPendingParams,
            AcpSeenParams,
            AcpPinParams,
            AcpSetDefaultParams,
            AcpOpenParams,
            AcpWorkerReplaceParams
        );
    }
    Ok(())
}

/// Dies with a daemon reply drifting off its recorded bytes, or a daemon param read differently
/// from the old frame lookups (`pinned` must be a bool, a `null` value is a value).
#[test]
fn every_recorded_daemon_reply_is_what_the_daemon_writes() -> TestResult {
    for (request, _) in pairs("daemon/pending-v1.jsonl")? {
        let params = &request["params"];
        assert_eq!(
            parse::<AcpPendingParams>(params).session_id,
            some(params, "sessionId")
        );
    }
    check("daemon/seen-v1.jsonl", &|params, reply| {
        assert_eq!(
            parse::<AcpSeenParams>(params).session_id,
            old_text(params, "sessionId")
        );
        Ok(result_bytes(reply).map(|_| method::empty()))
    })?;
    check("daemon/shutdown-v1.jsonl", &|_, reply| {
        Ok(result_bytes(reply).map(|_| method::empty()))
    })?;
    check("daemon/pin-v1.jsonl", &|params, reply| {
        let asked: AcpPinParams = parse(params);
        assert_eq!(asked.session_id, some(params, "sessionId"));
        assert_eq!(asked.pinned, params.get("pinned").and_then(Value::as_bool));
        assert_eq!(asked.cwd, some(params, "cwd"));
        Ok(result!(AcpPinResult, reply).map(|(r, _)| method::pin(r.pinned_ms)))
    })?;
    check("daemon/settings-v1.jsonl", &|_, reply| {
        Ok(result!(AcpSettingsResult, reply).map(|(r, _)| method::settings(r.rows, r.models)))
    })?;
    for (request, _) in pairs("daemon/set-default-v1.jsonl")? {
        let params = &request["params"];
        let asked: AcpSetDefaultParams = parse(params);
        assert_eq!(
            (asked.id, asked.value),
            (some(params, "id"), params.get("value").cloned())
        );
    }
    for (request, _) in pairs("daemon/open-v1.jsonl")? {
        let params = &request["params"];
        let asked: AcpOpenParams = parse(params);
        assert_eq!(
            (asked.name.as_str(), asked.text.as_str()),
            (old_text(params, "name"), old_text(params, "text"))
        );
    }
    for (request, _) in pairs("daemon/worker-replace-v1.jsonl")? {
        let params = &request["params"];
        let asked: AcpWorkerReplaceParams = parse(params);
        assert_eq!(
            (asked.cwd, asked.binary),
            (some(params, "cwd"), some(params, "binary"))
        );
    }
    check("daemon/worker-replace-cli-v1.jsonl", &|_, reply| {
        Ok(result!(AcpWorkerReplaceResult, reply).map(|(r, _)| method::worker_replace(r)))
    })?;
    check("daemon/session-list-v1.jsonl", &|_, reply| {
        Ok(result!(AcpDaemonSessionList, reply).map(|(list, _)| method::daemon_session_list(list)))
    })
}

/// Dies with a `_yi/host` reply drifting off what the worker wrote (a key renamed, reordered or
/// dropped by its shape), or a refusal the allowlist and payload check give differently. The
/// pairs were recorded from `yi acp --model faux/faux-1` (fixtures/acp/host; v6 holds v5's
/// requests re-recorded, then a view's nested args and a pause's extra key).
#[test]
fn every_recorded_host_reply_is_what_the_worker_writes() -> TestResult {
    let (mut rebuilt, mut refused) = (0_usize, 0_usize);
    for (request, reply) in pairs("host/host-v12.jsonl")? {
        let params = &request["params"];
        let verb = params["verb"].as_str().ok_or("a verb")?;
        let admitted = yi_acp::host::admit(verb, &params["payload"]);
        let frame: Value = serde_json::from_str(&reply)?;
        match (result_bytes(&reply), admitted) {
            (Some(bytes), Ok(_)) => {
                let result = frame["result"].as_object().cloned().ok_or("an object")?;
                let built = method::host(verb, result)?;
                assert_eq!(serde_json::to_string(&built)?, bytes, "{verb}");
                rebuilt = rebuilt.saturating_add(1);
            }
            (None, Err((code, message))) => {
                let error = &frame["error"];
                assert_eq!(
                    (error["code"].as_i64(), error["message"].as_str()),
                    (Some(code), Some(message.as_str()))
                );
                refused = refused.saturating_add(1);
            }
            (None, Ok(_)) => {
                let code = frame["error"]["code"].as_i64();
                assert_eq!(code, Some(yi_types::acp_method::HOST_FAILED), "{reply}");
            }
            (Some(_), Err(refusal)) => return Err(format!("{verb} refused {refusal:?}").into()),
        }
    }
    assert_eq!(
        (rebuilt, refused),
        (67, 32),
        "every recorded reply and admission refusal"
    );
    Ok(())
}

/// Dies with `_yi/stats` drifting off the bytes the worker answered with (fixtures/acp/turn).
#[test]
fn the_recorded_stats_reply_is_what_the_worker_writes() -> TestResult {
    check("turn/stats-v1.jsonl", &|params, reply| {
        assert_eq!(
            parse::<AcpSeenParams>(params).session_id,
            old_text(params, "sessionId")
        );
        Ok(result!(yi_types::wire::SessionStats, reply).map(|(stats, _)| method::stats(stats)))
    })
}
