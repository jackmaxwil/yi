use std::sync::{Arc, LazyLock};

use serde_json::{Value, json};
use yi_runtime::page_host::{self, Pages};
use yi_types::acp_method::parse_params;
use yi_types::acp_page::{
    AcpPageInputParams, AcpPageNote, AcpPageOpenParams, PAGE_CLOSE_METHOD, PAGE_METHOD,
    PAGE_OPEN_METHOD,
};

use crate::{AcpState, INTERNAL_ERROR, INVALID_PARAMS};

/// The browser pages this worker holds open for paired devices.
static PAGES: LazyLock<Arc<Pages>> = LazyLock::new(Arc::default);

fn is(method: &str) -> bool {
    yi_types::acp_page::PAGE_VERBS.contains(&method)
}

/// Who owns the pages of `yi acp` on stdio, where no daemon stamps a client: the one on the pipe.
const STDIO: &str = "client:stdio";

/// The params a page verb is read from: the daemon's stamp kept, or on stdio the pipe's client.
fn owned(params: &Value) -> Value {
    let mut params = params.clone();
    if let Some(fields) = params
        .as_object_mut()
        .filter(|_| !crate::daemon::served_worker())
    {
        fields.insert("peer".to_owned(), json!(STDIO));
    }
    params
}

fn told(note: &AcpPageNote) -> Value {
    json!({"jsonrpc": "2.0", "method": PAGE_METHOD, "params": note})
}

impl AcpState {
    /// A request no arm of the worker's table names: a page verb, a question to a
    /// language server, else the plain methods.
    pub(crate) fn handled(
        &mut self,
        request: Value,
        method: &str,
        params: &Value,
    ) -> Option<Result<Value, (i64, String)>> {
        match method {
            _ if is(method) => self.page(request, method, &owned(params)),
            _ if crate::method::lsp::handles(method) => self.lsp(request, method, params),
            _ => Some(self.handle(method, params)),
        }
    }

    /// A session that closed: its cells stop and its pages close.
    pub(crate) fn closed(&mut self, session: &str) {
        self.user_cells.close(session);
        PAGES.close_session(session);
    }

    /// A page verb sent as a request. `_yi/page_open` is judged by the session's wall and
    /// answered from a blocking task, since an engine takes time to start.
    fn page(
        &mut self,
        request: Value,
        method: &str,
        params: &Value,
    ) -> Option<Result<Value, (i64, String)>> {
        if method != PAGE_OPEN_METHOD {
            let ask: AcpPageInputParams = parse_params(params);
            let sent = PAGES.send(&ask, method == PAGE_CLOSE_METHOD);
            let refused = |refused| (INVALID_PARAMS, refused);
            return Some(sent.map(|()| crate::method::empty()).map_err(refused));
        }
        if let Ok(id) = Self::session_id(params) {
            self.ensure_loaded(&id);
        }
        let resolver = match self.session(params) {
            Ok((handle, _)) => handle.host.resolver(),
            Err(error) => return Some(Err(error)),
        };
        let Some(resolver) = resolver else {
            return Some(Err((INTERNAL_ERROR, "no resolver is attached".to_owned())));
        };
        let ask: AcpPageOpenParams = parse_params(params);
        let (sink, notes) = (Arc::clone(&self.sink), Arc::clone(&self.sink));
        let tell: page_host::Tell = Arc::new(move |note| notes(&told(&note)));
        tokio::spawn(async move {
            let open = move || {
                let shim = std::env::current_exe().map_err(|error| format!("page: {error}"))?;
                page_host::open(&PAGES, &resolver, &shim, &ask, tell)
            };
            let answer = match tokio::task::spawn_blocking(open).await {
                Ok(Ok(())) => Ok(crate::method::empty()),
                Ok(Err(refused)) => Err((INVALID_PARAMS, refused)),
                Err(error) => Err((INTERNAL_ERROR, format!("the page task failed: {error}"))),
            };
            crate::respond(&sink, request, answer);
        });
        None
    }

    /// A page input or close sent with no id, which has no answer: a page that is gone says
    /// so where its watcher listens, and an input not taken is a note there.
    pub(crate) fn page_told(&self, method: &str, params: &Value) {
        if !is(method) {
            return;
        }
        let params = &owned(params);
        let ask: AcpPageInputParams = parse_params(params);
        let close = method == PAGE_CLOSE_METHOD;
        let Err(refused) = PAGES.send(&ask, close) else {
            return;
        };
        if close || method == PAGE_OPEN_METHOD {
            return;
        }
        let gone = refused.starts_with("no open page");
        let (closed, note) = if gone {
            (Some(refused), None)
        } else {
            (None, Some(refused))
        };
        let note = AcpPageNote {
            session_id: ask.session_id,
            page: ask.page,
            peer: ask.peer,
            closed,
            note,
            ..AcpPageNote::default()
        };
        (self.sink)(&told(&note));
    }
}
