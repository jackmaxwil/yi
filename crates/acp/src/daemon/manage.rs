//! Daemon-handled Plugins, MCP, and Providers requests (`_yi/ext_list`, `_yi/ext_act`, `_yi/login`).
use serde_json::{Value, json};
use yi_types::manage::{ManageAction, ManageKind};

use super::{ClientId, Input, Supervisor, error_frame, result_frame};

pub(super) const VERBS: [&str; 3] = ["_yi/ext_list", "_yi/ext_act", "_yi/login"];

impl Supervisor {
    /// Runs off the routing loop: a plugin download or an MCP login takes seconds to minutes,
    /// and every client and worker waits on that loop. The answer is the rows as they now are.
    pub(super) fn manage(
        &mut self,
        client: ClientId,
        id: Option<Value>,
        method: &str,
        frame: &Value,
    ) {
        let Some(id) = id else { return };
        let home = self.options.home.clone();
        let act = method == "_yi/ext_act";
        let login = method == "_yi/login";
        let params = frame.pointer("/params").cloned().unwrap_or(Value::Null);
        let refused = match params["action"] == "openFile" {
            true => self.refuse_peer(client, method, "opens a file on this host's own screen"),
            false => None,
        };
        if let Some(refused) = refused {
            return self.send_client(client, error_frame(id, -32002, &refused));
        }
        let input = self.input.clone();
        tokio::task::spawn_blocking(move || {
            let answer = if login {
                login_of(&params).and_then(|(id, key)| yi_runtime::manage::paste(&home, &id, &key))
            } else if act {
                act_of(&params).and_then(|(kind, name, action, target)| {
                    yi_runtime::manage::act(&home, &kind, &name, &action, target.as_deref())
                })
            } else {
                yi_runtime::manage::list(&home)
            };
            let line = match answer {
                Ok(rows) => result_frame(id, json!({"rows": rows})),
                Err(why) => error_frame(id, -32602, &why),
            };
            let _ = input.send(Input::Answer(client, line));
        });
    }
}

type Act = (ManageKind, String, ManageAction, Option<String>);

fn login_of(params: &Value) -> Result<(String, String), String> {
    let asked: yi_types::acp_method::AcpLoginParams = yi_types::acp_method::parse_params(params);
    if asked.id.is_empty() {
        return Err("a login names id".to_owned());
    }
    if asked.key.is_empty() {
        return Err("a login names key".to_owned());
    }
    Ok((asked.id, asked.key))
}

fn act_of(params: &Value) -> Result<Act, String> {
    let field = |name: &str| {
        params
            .get(name)
            .cloned()
            .ok_or_else(|| format!("an action names kind, id and action; {name} is missing"))
    };
    let kind = serde_json::from_value(field("kind")?).map_err(|error| error.to_string())?;
    let name = field("id")?
        .as_str()
        .map(str::to_owned)
        .ok_or("id is not a string")?;
    let action = serde_json::from_value(field("action")?).map_err(|error| error.to_string())?;
    let target = params
        .get("target")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Ok((kind, name, action, target))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_action_request_without_its_id_is_refused_by_name() {
        let refused = act_of(&json!({"kind": "plugin", "action": "install"}));
        assert!(refused.is_err_and(|why| why.contains("id is missing")));
    }

    #[test]
    fn a_complete_action_request_decodes() -> Result<(), String> {
        let (kind, id, action, _) =
            act_of(&json!({"kind": "mcp", "id": "web", "action": "openFile"}))?;
        assert_eq!(
            (kind, id.as_str(), action),
            (ManageKind::Mcp, "web", ManageAction::OpenFile)
        );
        Ok(())
    }

    #[test]
    fn a_login_request_names_both_id_and_key() {
        assert_eq!(
            login_of(&json!({"id": "exa"})),
            Err("a login names key".to_owned())
        );
        assert_eq!(
            login_of(&json!({"key": "k"})),
            Err("a login names id".to_owned())
        );
        assert_eq!(
            login_of(&json!({"id": "exa", "key": "k"})),
            Ok(("exa".to_owned(), "k".to_owned()))
        );
    }
}
