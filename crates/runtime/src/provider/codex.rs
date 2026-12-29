use std::path::Path;
use std::process::Command;

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use yi_ai::auth::{AuthKind, Resolved};
use yi_types::CODEX_ORIGINATOR;
use yi_types::model::Model;

const STREAM_EXCLUSIONS: &str = "delta.sequence_number,reasoning.added.encrypted_content";
const DEFAULT_BETA_FEATURES: &str = "remote_compaction_v2";

#[derive(Clone)]
pub struct RequestContext {
    pub session_id: Option<String>,
    pub thread_id: Option<String>,
    pub originator: String,
    pub user_agent: std::sync::OnceLock<String>,
    pub organization: Option<String>,
    pub project: Option<String>,
    pub beta_features: Option<String>,
    pub turn_state: yi_ai::request::CodexTurnState,
    pub residency: Option<String>,
    pub subagent: Option<String>,
    pub compress_body: bool,
    pub window_number: u32,
    pub installation_id: String,
    pub turn_id: String,
    pub context_window_id: String,
    pub root_turn_id: String,
    pub agent_name: String,
    pub thread_source: String,
    pub turn_trigger: String,
    pub sandbox: String,
    pub sandbox_mode: String,
    pub analytics_enabled: bool,
    pub turn_started_at_unix_ms: u64,
    pub workspace: std::sync::OnceLock<(String, Value)>,
    pub prompt_cache_key: PromptCacheKey,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PromptCacheKey {
    #[default]
    SessionDerived,
    Custom(String),
    Omit,
}

impl RequestContext {
    pub fn new(session_id: Option<String>) -> Self {
        let now = yi_session::now_ms();
        let seed = session_id.clone().unwrap_or_default();
        let turn_id = id_from(&format!("turn:{seed}:{now}"), now);
        Self {
            thread_id: session_id.clone(),
            session_id,
            originator: CODEX_ORIGINATOR.to_owned(),
            user_agent: std::sync::OnceLock::new(),
            organization: std::env::var("OPENAI_ORGANIZATION").ok(),
            project: std::env::var("OPENAI_PROJECT").ok(),
            beta_features: Some(DEFAULT_BETA_FEATURES.to_owned()),
            turn_state: yi_ai::request::CodexTurnState::default(),
            residency: None,
            subagent: None,
            compress_body: true,
            window_number: 0,
            installation_id: id_v4_from(&format!("installation:{seed}")),
            root_turn_id: turn_id.clone(),
            turn_id,
            context_window_id: id_from(&format!("context:{seed}:{now}"), now),
            agent_name: "/root".to_owned(),
            thread_source: "user".to_owned(),
            turn_trigger: "exec".to_owned(),
            sandbox: platform_sandbox(),
            sandbox_mode: "read-only".to_owned(),
            analytics_enabled: true,
            turn_started_at_unix_ms: now,
            workspace: std::sync::OnceLock::new(),
            prompt_cache_key: PromptCacheKey::SessionDerived,
        }
    }

    pub fn cache_key(&self) -> Option<String> {
        match &self.prompt_cache_key {
            PromptCacheKey::SessionDerived => {
                let session = self.session_id.as_deref()?;
                if self.thread_source == "user" || self.subagent.is_none() {
                    Some(session.to_owned())
                } else {
                    Some(format!("{}:{session}", self.thread_source))
                }
            }
            PromptCacheKey::Custom(key) => Some(key.clone()),
            PromptCacheKey::Omit => None,
        }
    }

    pub fn turn_state(&self) -> yi_ai::request::CodexTurnState {
        self.turn_state.clone()
    }

    pub fn headers(
        &self,
        credential: &Resolved,
        model: &Model,
        reasoning_effort: &str,
    ) -> Vec<(String, String)> {
        let chatgpt = credential.kind == AuthKind::Oauth;
        let model_id = model.id.as_str();
        let mut headers = credential.headers.clone();
        let user_agent = self
            .user_agent
            .get_or_init(|| yi_ai::codex_client_user_agent(&self.originator));
        for (name, value) in yi_ai::refresh::codex_client_headers(&self.originator, user_agent) {
            push(&mut headers, name, &value);
        }
        if let Some(session_id) = &self.session_id {
            push(&mut headers, "session-id", session_id);
            push(
                &mut headers,
                "x-codex-window-id",
                &format!("{session_id}:{}", self.window_number),
            );
        }
        if let Some(thread_id) = &self.thread_id {
            push(&mut headers, "thread-id", thread_id);
            push(&mut headers, "x-client-request-id", thread_id);
        }
        push(&mut headers, "accept", "text/event-stream");
        push(&mut headers, "accept-encoding", "zstd,gzip");
        if self.compress_body && chatgpt {
            push(&mut headers, "content-encoding", "zstd");
        }
        push(&mut headers, "x-codex-exclude", "tools,usage.attribution");
        push(
            &mut headers,
            "x-codex-exclude-stream-fields",
            STREAM_EXCLUSIONS,
        );
        push_opt(
            &mut headers,
            "x-codex-beta-features",
            self.beta_features.as_deref(),
        );
        if chatgpt && !model_id.is_empty() {
            push(
                &mut headers,
                "x-codex-routing-hint",
                &format!("model={model_id}"),
            );
        }
        push(
            &mut headers,
            "x-codex-turn-metadata",
            &self.turn_metadata(model, reasoning_effort),
        );
        let turn_state = self.turn_state.lock().ok().and_then(|held| held.clone());
        push_opt(&mut headers, "x-codex-turn-state", turn_state.as_deref());
        push_opt(
            &mut headers,
            "OpenAI-Organization",
            self.organization.as_deref(),
        );
        push_opt(&mut headers, "OpenAI-Project", self.project.as_deref());
        push_opt(
            &mut headers,
            "x-openai-internal-codex-residency",
            self.residency.as_deref(),
        );
        push_opt(&mut headers, "x-openai-subagent", self.subagent.as_deref());
        if model.use_responses_lite() {
            push(
                &mut headers,
                "x-openai-internal-codex-responses-lite",
                "true",
            );
        }
        if let Some(account) = &credential.org {
            push(&mut headers, "chatgpt-account-id", account);
        }
        headers
    }

    fn turn_metadata(&self, model: &Model, effort: &str) -> String {
        let window_id = self
            .session_id
            .as_ref()
            .map(|session| format!("{session}:{}", self.window_number));
        let mut metadata = Map::new();
        metadata.insert(
            "installation_id".to_owned(),
            Value::String(self.installation_id.clone()),
        );
        metadata.insert(
            "session_id".to_owned(),
            Value::String(self.session_id.clone().unwrap_or_default()),
        );
        metadata.insert(
            "thread_id".to_owned(),
            Value::String(self.thread_id.clone().unwrap_or_default()),
        );
        metadata.insert(
            "agent_name".to_owned(),
            Value::String(self.agent_name.clone()),
        );
        metadata.insert("turn_id".to_owned(), Value::String(self.turn_id.clone()));
        metadata.insert(
            "window_id".to_owned(),
            window_id.map_or(Value::Null, Value::String),
        );
        metadata.insert("window_number".to_owned(), Value::from(self.window_number));
        metadata.insert(
            "context_window_id".to_owned(),
            Value::String(self.context_window_id.clone()),
        );
        metadata.insert("request_kind".to_owned(), Value::String("turn".to_owned()));
        metadata.insert(
            "history_initialization".to_owned(),
            Value::String("new".to_owned()),
        );
        metadata.insert(
            "root_turn_id".to_owned(),
            Value::String(self.root_turn_id.clone()),
        );
        metadata.insert(
            "thread_source".to_owned(),
            Value::String(self.thread_source.clone()),
        );
        metadata.insert(
            "turn_trigger".to_owned(),
            Value::String(self.turn_trigger.clone()),
        );
        metadata.insert("sandbox".to_owned(), Value::String(self.sandbox.clone()));
        metadata.insert(
            "sandbox_mode".to_owned(),
            Value::String(self.sandbox_mode.clone()),
        );
        metadata.insert("auto_review_enabled".to_owned(), Value::Bool(false));
        for flag in ["node_repl_auto_review_required", "node_repl_disabled"] {
            let set = model
                .codex_meta()
                .and_then(|meta| meta.get("extra")?.get(flag)?.as_bool());
            metadata.insert(flag.to_owned(), Value::Bool(set.unwrap_or(false)));
        }
        let (workspace_cwd, workspace) = self.workspace.get_or_init(workspace_metadata);
        if !workspace_cwd.is_empty() && workspace.is_object() {
            let mut workspaces = Map::new();
            workspaces.insert(workspace_cwd.clone(), workspace.clone());
            metadata.insert("workspaces".to_owned(), Value::Object(workspaces));
        }
        metadata.insert(
            "turn_started_at_unix_ms".to_owned(),
            Value::from(self.turn_started_at_unix_ms),
        );
        metadata.insert(
            "analytics_enabled".to_owned(),
            Value::Bool(self.analytics_enabled),
        );
        metadata.insert("model".to_owned(), Value::String(model.id.clone()));
        if !effort.is_empty() {
            metadata.insert(
                "reasoning_effort".to_owned(),
                Value::String(effort.to_owned()),
            );
        }
        Value::Object(metadata).to_string()
    }
}

fn id_from(seed: &str, now: u64) -> String {
    let mut input = seed.as_bytes().to_vec();
    input.extend(now.to_le_bytes());
    let digest = Sha256::digest(&input);
    let mut bytes = [0u8; 16];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = digest[index];
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x70;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    uuid_text(&bytes)
}

fn id_v4_from(seed: &str) -> String {
    let digest = Sha256::digest(seed.as_bytes());
    let mut bytes = [0u8; 16];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = digest[index];
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    uuid_text(&bytes)
}

fn uuid_text(bytes: &[u8; 16]) -> String {
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    )
}

fn platform_sandbox() -> String {
    if cfg!(target_os = "macos") {
        "seatbelt".to_owned()
    } else {
        "none".to_owned()
    }
}

fn workspace_metadata() -> (String, Value) {
    let cwd = std::env::current_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    workspace_metadata_in(cwd)
}

#[expect(
    clippy::disallowed_methods,
    reason = "turn metadata mirrors the workspace identity recorded by the Codex client"
)]
fn workspace_metadata_in(cwd: String) -> (String, Value) {
    if cwd.is_empty() || !Path::new(&cwd).is_dir() {
        return (String::new(), Value::Null);
    }
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .arg("-C")
            .arg(&cwd)
            .args(args)
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let value = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        (!value.is_empty()).then_some(value)
    };
    let Some(top) = git(&["rev-parse", "--show-toplevel"]) else {
        return (String::new(), Value::Null);
    };
    let mut remotes = Map::new();
    for name in ["forge", "github", "origin"] {
        if let Some(url) = git(&["remote", "get-url", name]).and_then(without_userinfo) {
            remotes.insert(name.to_owned(), Value::String(url));
        }
    }
    let mut workspace = Map::new();
    if !remotes.is_empty() {
        workspace.insert("associated_remote_urls".to_owned(), Value::Object(remotes));
    }
    if let Some(hash) = git(&["rev-parse", "HEAD"]) {
        workspace.insert("latest_git_commit_hash".to_owned(), Value::String(hash));
    }
    let has_changes = git(&["status", "--porcelain"]).is_some();
    workspace.insert("has_changes".to_owned(), Value::Bool(has_changes));
    (top, Value::Object(workspace))
}

fn without_userinfo(url: String) -> Option<String> {
    let Some((scheme, rest)) = url.split_once("://") else {
        return Some(url);
    };
    let Some(host) = yi_types::url::url_authority(&url) else {
        return Some(url);
    };
    let end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    let (_, path) = rest.split_at_checked(end)?;
    if path.contains('@') {
        return None;
    }
    Some(format!("{scheme}://{host}{path}"))
}

fn push(headers: &mut Vec<(String, String)>, name: &str, value: &str) {
    headers.push((name.to_owned(), value.to_owned()));
}

fn push_opt(headers: &mut Vec<(String, String)>, name: &str, value: Option<&str>) {
    if let Some(value) = value.filter(|value| !value.is_empty()) {
        push(headers, name, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use yi_ai::auth::{AuthKind, Secret};

    fn credential() -> Resolved {
        Resolved {
            secret: Secret::new("token-test".to_owned()),
            kind: AuthKind::Oauth,
            headers: Vec::new(),
            org: Some("account-test".to_owned()),
            expires: None,
            project: None,
        }
    }

    fn catalog_model(id: &str) -> Model {
        yi_ai::catalog::Catalog::bundled()
            .get("openai-codex", id)
            .cloned()
            .unwrap()
    }

    fn model() -> Model {
        let mut model = catalog_model("gpt-6.3-astra");
        model.id = "gpt-5.5".to_owned();
        model.compat = None;
        model
    }

    fn names(headers: &[(String, String)]) -> Vec<&str> {
        let mut names: Vec<&str> = headers.iter().map(|(name, _)| name.as_str()).collect();
        names.sort_unstable();
        names
    }

    fn context() -> RequestContext {
        let mut context = RequestContext::new(Some("session-reference".to_owned()));
        context.thread_id = Some("thread-reference".to_owned());
        context.installation_id = "installation-reference".to_owned();
        context.turn_id = "turn-reference".to_owned();
        context.root_turn_id = "turn-reference".to_owned();
        context.context_window_id = "context-reference".to_owned();
        context.turn_started_at_unix_ms = 123;
        let _ = context
            .workspace
            .set(("/workspace".to_owned(), json!({"has_changes": true})));
        context.compress_body = true;
        let _ = context.user_agent.set(
            "codex_exec/0.180.0 (Mac OS 27.4.0; arm64) ghostty/1.4.0 (codex_exec; 0.180.0)"
                .to_owned(),
        );
        context
    }

    #[test]
    fn remote_urls_leave_out_embedded_credentials() {
        let url = "https://user:token@example.com/apex/yi.git".to_owned();
        assert_eq!(
            without_userinfo(url).as_deref(),
            Some("https://example.com/apex/yi.git")
        );
        let scp = "git@example.com:apex/yi.git".to_owned();
        assert_eq!(without_userinfo(scp.clone()), Some(scp));
        let slash = "https://user:pa/ss@example.com/apex/yi.git".to_owned();
        assert_eq!(without_userinfo(slash), None);
    }

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test builds a git repository"
    )]
    fn workspace_metadata_leaves_credentials_out_of_remote_urls()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = std::env::temp_dir().join(format!("yi-codex-remote-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let git = |args: &[&str]| Command::new("git").arg("-C").arg(&dir).args(args).status();
        git(&["init", "-q"])?;
        git(&[
            "remote",
            "add",
            "origin",
            "https://user:token@example.com/apex/yi.git",
        ])?;
        let (_, workspace) = workspace_metadata_in(dir.to_string_lossy().into_owned());
        std::fs::remove_dir_all(&dir)?;
        assert_eq!(
            workspace["associated_remote_urls"]["origin"],
            "https://example.com/apex/yi.git"
        );
        Ok(())
    }

    #[test]
    fn fixed_headers_match_the_reference_vector_exactly() {
        let headers = context().headers(&credential(), &model(), "medium");
        let map: std::collections::BTreeMap<_, _> = headers.iter().cloned().collect();
        assert_eq!(map.get("originator"), Some(&CODEX_ORIGINATOR.to_owned()));
        assert_eq!(
            map.get("user-agent"),
            Some(
                &"codex_exec/0.180.0 (Mac OS 27.4.0; arm64) ghostty/1.4.0 (codex_exec; 0.180.0)"
                    .to_owned()
            )
        );
        assert_eq!(map.get("version"), Some(&"0.180.0".to_owned()));
        assert_eq!(map.get("session-id"), Some(&"session-reference".to_owned()));
        assert_eq!(map.get("thread-id"), Some(&"thread-reference".to_owned()));
        assert_eq!(
            map.get("x-client-request-id"),
            Some(&"thread-reference".to_owned())
        );
        assert_eq!(
            map.get("x-codex-window-id"),
            Some(&"session-reference:0".to_owned())
        );
        assert_eq!(
            map.get("x-codex-routing-hint"),
            Some(&"model=gpt-5.5".to_owned())
        );
        assert_eq!(map.get("accept"), Some(&"text/event-stream".to_owned()));
        assert_eq!(map.get("accept-encoding"), Some(&"zstd,gzip".to_owned()));
        assert_eq!(map.get("content-encoding"), Some(&"zstd".to_owned()));
        assert_eq!(
            map.get("x-codex-exclude"),
            Some(&"tools,usage.attribution".to_owned())
        );
        assert_eq!(
            map.get("x-codex-exclude-stream-fields"),
            Some(&STREAM_EXCLUSIONS.to_owned())
        );
        assert_eq!(
            map.get("x-codex-beta-features"),
            Some(&DEFAULT_BETA_FEATURES.to_owned())
        );
        assert_eq!(
            map.get("chatgpt-account-id"),
            Some(&"account-test".to_owned())
        );
        let metadata: Value = serde_json::from_str(
            map.get("x-codex-turn-metadata")
                .map(String::as_str)
                .unwrap_or("{}"),
        )
        .unwrap();
        assert_eq!(metadata["turn_id"], "turn-reference");
        assert_eq!(metadata["window_id"], "session-reference:0");
        assert_eq!(metadata["model"], "gpt-5.5");
        assert_eq!(metadata["reasoning_effort"], "medium");
        assert_eq!(metadata["workspaces"]["/workspace"]["has_changes"], true);
    }

    #[test]
    fn conditional_headers_require_real_values_and_are_absent_by_default() {
        let mut context = context();
        context.beta_features = None;
        let absent = context.headers(&credential(), &model(), "medium");
        for name in [
            "x-codex-beta-features",
            "x-codex-turn-state",
            "x-openai-internal-codex-residency",
            "x-openai-subagent",
        ] {
            assert!(
                !absent.iter().any(|(candidate, _)| candidate == name),
                "{name}"
            );
        }
        context.organization = Some("org-test".to_owned());
        context.project = Some("project-test".to_owned());
        context.beta_features = Some("beta-one,beta-two".to_owned());
        if let Ok(mut slot) = context.turn_state.lock() {
            *slot = Some("turn-token".to_owned());
        }
        context.residency = Some("us".to_owned());
        context.subagent = Some("worker".to_owned());
        let present = context.headers(&credential(), &model(), "medium");
        for (name, value) in [
            ("OpenAI-Organization", "org-test"),
            ("OpenAI-Project", "project-test"),
            ("x-codex-beta-features", "beta-one,beta-two"),
            ("x-codex-turn-state", "turn-token"),
            ("x-openai-internal-codex-residency", "us"),
            ("x-openai-subagent", "worker"),
        ] {
            assert_eq!(
                present
                    .iter()
                    .filter(|(candidate, current)| candidate == name && current == value)
                    .count(),
                1,
                "{name}"
            );
        }
    }

    #[test]
    fn long_identifiers_are_not_truncated() {
        let session = "s".repeat(80);
        let mut context = context();
        context.session_id = Some(session.clone());
        context.thread_id = Some(session.clone());
        let headers = context.headers(&credential(), &model(), "medium");
        assert!(
            headers
                .iter()
                .any(|(name, value)| name == "session-id" && value == &session)
        );
        assert!(
            headers
                .iter()
                .any(|(name, value)| name == "thread-id" && value == &session)
        );
    }

    #[test]
    fn absent_optional_headers_stay_absent() {
        let mut context = context();
        context.organization = None;
        context.project = None;
        context.residency = None;
        let headers = context.headers(&credential(), &model(), "medium");
        for name in [
            "OpenAI-Organization",
            "OpenAI-Project",
            "x-openai-internal-codex-residency",
        ] {
            assert!(
                !headers.iter().any(|(candidate, _)| candidate == name),
                "{name}"
            );
        }
    }

    #[test]
    fn each_auth_mode_sends_the_header_set_codex_0_180_0_sends() {
        let astra = catalog_model("gpt-6.3-astra");
        let mut chatgpt = vec![
            "accept",
            "accept-encoding",
            "chatgpt-account-id",
            "content-encoding",
            "originator",
            "session-id",
            "thread-id",
            "user-agent",
            "version",
            "x-client-request-id",
            "x-codex-beta-features",
            "x-codex-exclude",
            "x-codex-exclude-stream-fields",
            "x-codex-routing-hint",
            "x-codex-turn-metadata",
            "x-codex-window-id",
            "x-openai-internal-codex-responses-lite",
        ];
        let headers = context().headers(&credential(), &astra, "low");
        assert_eq!(names(&headers), chatgpt);
        let metadata: Value = headers
            .iter()
            .find(|(name, _)| name == "x-codex-turn-metadata")
            .and_then(|(_, value)| serde_json::from_str(value).ok())
            .unwrap();
        assert_eq!(metadata["node_repl_auto_review_required"], true);
        assert_eq!(metadata["node_repl_disabled"], false);
        let mut key = credential();
        key.kind = AuthKind::ApiKey;
        key.org = None;
        chatgpt.retain(|name| {
            !matches!(
                *name,
                "chatgpt-account-id" | "content-encoding" | "x-codex-routing-hint"
            )
        });
        assert_eq!(names(&context().headers(&key, &astra, "low")), chatgpt);
    }
}
