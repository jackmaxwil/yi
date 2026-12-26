use serde_json::Value;
use yi_types::acp_app::{AcpQuotaParams, AcpSecretParams};
use yi_types::acp_method::AcpSlashParams;

use crate::{AcpState, respond};

impl AcpState {
    /// `_yi/slash`: `/quota`, `/compact` and a server's prompt run off the request loop so
    /// `session/cancel` keeps being served while they wait; every other verb is inline.
    pub(crate) async fn slash(
        &mut self,
        request: Value,
        params: &Value,
    ) -> Option<Result<Value, (i64, String)>> {
        let asked: AcpSlashParams = crate::method::parse(params);
        let line = asked.line.trim();
        let (command, args) = yi_runtime::slash::split(line);
        if command == "reload" {
            return Some(self.reload_session(params).await);
        }
        let prompt = yi_runtime::slash::prompt_named(command).is_some();
        if !prompt && !matches!(command, "quota" | "compact") {
            return Some(self.handle("_yi/slash", params));
        }
        if let Ok(id) = Self::session_id(params) {
            self.ensure_loaded(&id);
        }
        let (handle, _) = match self.session(params) {
            Ok(found) => found,
            Err(error) => return Some(Err(error)),
        };
        let args = args.to_owned();
        let session = std::sync::Arc::clone(&handle.session);
        let sink = std::sync::Arc::clone(&self.sink);
        if command == "compact" {
            tokio::spawn(async move {
                let text = yi_runtime::slash::compact(&session, &args).await;
                respond(&sink, request, Ok(crate::method::text(text)));
            });
        } else if prompt {
            let (host, command) = (std::sync::Arc::clone(&handle.host), command.to_owned());
            tokio::task::spawn_blocking(move || {
                let text = yi_runtime::slash::mcp_prompt(&session, &host, &command, &args);
                let text = text.unwrap_or_else(|| format!("unknown command: /{command}"));
                respond(&sink, request, Ok(crate::method::text(text)));
            });
        } else {
            tokio::task::spawn_blocking(move || {
                let text = yi_runtime::quota_view::verb(&session, &args);
                respond(&sink, request, Ok(crate::method::text(text)));
            });
        }
        None
    }

    /// `_yi/secret` and `_yi/quota`: the keychain's own tool runs, a provider is asked over the
    /// network, so each is waited for off the request loop.
    pub(crate) fn aside(
        &mut self,
        request: Value,
        method: &str,
        params: &Value,
    ) -> Option<Result<Value, (i64, String)>> {
        if let Ok(id) = Self::session_id(params) {
            self.ensure_loaded(&id);
        }
        let (handle, _) = match self.session(params) {
            Ok(found) => found,
            Err(error) => return Some(Err(error)),
        };
        let session = std::sync::Arc::clone(&handle.session);
        let sink = std::sync::Arc::clone(&self.sink);
        if method == "_yi/quota" {
            let asked: AcpQuotaParams = crate::method::parse(params);
            tokio::task::spawn_blocking(move || {
                let provider = session.model().provider;
                let read = yi_runtime::quota_view::collect(&provider, &asked.provider);
                let now = yi_runtime::session_store::now_ms();
                let rows = read.map(|read| yi_runtime::quota_view::rows(read, now));
                let answer = rows.map(crate::method::quota);
                respond(&sink, request, answer.map_err(|error| (-32602, error)));
            });
            return None;
        }
        let asked: AcpSecretParams = crate::method::parse(params);
        tokio::task::spawn_blocking(move || {
            let kept = session.keep_secret(&asked.name, asked.value.expose());
            respond(&sink, request, Ok(crate::method::secret(kept)));
        });
        None
    }
}
