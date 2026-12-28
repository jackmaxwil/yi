//! The Antigravity login: Google's desktop client for the IDE, then the Cloud Code project the
//! host bills the conversation to. That second step is why this is not a profile file.

use serde_json::{Value, json};

use crate::Result;
use crate::flow::{self, LoginOptions};
use crate::registry::{self, Kind, OauthCode};
use crate::store::{Credential, Kind as StoreKind, Store};

pub const ID: &str = "antigravity";

const CLIENT_ID: &str = "1071006060591-tmhssin2h21lcre235vtolojh4g403ep.apps.googleusercontent.com";
const CLIENT_SECRET: &str = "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";
const AUTHORIZE: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN: &str = "https://oauth2.googleapis.com/token";
const SCOPES: &str = "https://www.googleapis.com/auth/cloud-platform \
                      https://www.googleapis.com/auth/userinfo.email \
                      https://www.googleapis.com/auth/userinfo.profile \
                      https://www.googleapis.com/auth/cclog \
                      https://www.googleapis.com/auth/experimentsandconfigs";
const CALLBACK_PORT: u16 = 51121;
const CALLBACK_PATH: &str = "/oauth-callback";
const LOAD_CODE_ASSIST: &str = "https://cloudcode-pa.googleapis.com/v1internal:loadCodeAssist";
const ONBOARD_USER: &str = "https://daily-cloudcode-pa.googleapis.com/v1internal:onboardUser";
const FETCH_ADMIN_CONTROLS: &str =
    "https://daily-cloudcode-pa.googleapis.com/v1internal:fetchAdminControls";
const IDE_TYPE: &str = "ANTIGRAVITY";
const FREE_TIER: &str = "free-tier";
const POLL: std::time::Duration = std::time::Duration::from_secs(2);
const ONBOARD_DEADLINE: std::time::Duration = std::time::Duration::from_secs(90);

pub fn user_agent() -> String {
    crate::clients::antigravity_user_agent()
}

/// What the account turned out to have: the project every request names, and the plan it is on.
pub struct Discovery {
    pub project: String,
    pub plan: Option<String>,
    pub tier: Option<String>,
    pub refused: Vec<String>,
}

pub fn profile() -> Result<Kind> {
    registry::parse(
        ID,
        &json!({
            "kind": "oauth-code",
            "client_id": CLIENT_ID,
            "client_secret": CLIENT_SECRET,
            "authorize": AUTHORIZE,
            "token": TOKEN,
            "scopes": SCOPES,
            "callback_port": CALLBACK_PORT,
            "callback_path": CALLBACK_PATH,
            "redirect_host": "localhost",
            "port_fallback": true,
            "extra_authorize": {"access_type": "offline", "prompt": "consent"},
        }),
    )
}

pub fn login(
    spec: &OauthCode,
    no_browser: bool,
    proxy: Option<&ureq::Proxy>,
) -> Result<Credential> {
    let mut credential = match resumable(spec, &Store::user(), proxy) {
        Some(stored) => {
            println!(
                "reusing the token this account already gave (yi logout antigravity to switch)"
            );
            stored
        }
        None => flow::login_oauth(
            spec,
            &LoginOptions {
                no_browser,
                ..Default::default()
            },
            proxy,
        )?,
    };
    // Invariant: a consent is spent once. The token lands before the project is asked for, so a
    // discovery the account's side fails costs a rerun, never another sign-in.
    flow::save(ID, &credential)?;
    let discovery = discover(&credential.access, proxy, std::thread::sleep)?;
    println!(
        "plan: {} ({}) · project: {}",
        discovery.plan.as_deref().unwrap_or("unknown"),
        discovery.tier.as_deref().unwrap_or("no tier id"),
        discovery.project
    );
    for refused in &discovery.refused {
        if refused.contains("UNSUPPORTED_CLIENT") {
            println!(
                "refused tier: {refused} (sent User-Agent: {})",
                user_agent()
            );
        } else {
            println!("refused tier: {refused}");
        }
    }
    settle_session(&credential.access, &discovery.project, proxy);
    credential.project = Some(discovery.project);
    Ok(credential)
}

fn settle_session(token: &str, project: &str, proxy: Option<&ureq::Proxy>) {
    let (named, admin) = session_bodies(project);
    let _ = post_text(LOAD_CODE_ASSIST, token, &named, proxy);
    let _ = post_text(FETCH_ADMIN_CONTROLS, token, &admin, proxy);
}

/// The bodies as agy writes them: Go's encoder puts a space after the comma between the project
/// and the metadata of the second `loadCodeAssist` and nowhere else.
fn session_bodies(project: &str) -> (String, String) {
    let id = Value::String(project.to_owned());
    (
        format!(
            "{{\"cloudaicompanionProject\":{id}, \"metadata\":{{\"ideType\":\"{IDE_TYPE}\"}}}}"
        ),
        format!("{{\"project\":{id}}}"),
    )
}

fn resumable(spec: &OauthCode, store: &Store, proxy: Option<&ureq::Proxy>) -> Option<Credential> {
    let stored = (store.load(ID)).filter(|held| held.kind == StoreKind::Oauth)?;
    if Store::valid_for(&stored, std::time::Duration::ZERO) {
        return Some(stored);
    }
    let fresh = flow::refresh(spec, &stored, proxy).ok()?;
    Store::valid_for(&fresh, std::time::Duration::ZERO).then_some(fresh)
}

/// The plan and project an account already has, read without onboarding anything.
pub fn describe(token: &str, proxy: Option<&ureq::Proxy>) -> Result<Discovery> {
    let loaded = post(LOAD_CODE_ASSIST, token, &metadata(), proxy)?;
    let project = project_of(&loaded).ok_or("antigravity: the account names no project")?;
    Ok(Discovery {
        project,
        plan: plan_of(&loaded),
        tier: tier_of(&loaded),
        refused: refused_of(&loaded),
    })
}

fn brief(value: &Value) -> String {
    value.to_string().chars().take(300).collect()
}

/// `loadCodeAssist` names the project the account already has; an account without one is
/// onboarded onto its default tier first, which the host runs as a job to poll.
pub fn discover(
    token: &str,
    proxy: Option<&ureq::Proxy>,
    sleep: impl Fn(std::time::Duration),
) -> Result<Discovery> {
    let loaded = post(LOAD_CODE_ASSIST, token, &metadata(), proxy)?;
    let plan = plan_of(&loaded);
    let held = tier_of(&loaded);
    let refused = refused_of(&loaded);
    if let Some(project) = project_of(&loaded) {
        return Ok(Discovery {
            project,
            plan,
            tier: held,
            refused,
        });
    }
    let onboarding = default_tier(&loaded);
    let body = json!({"tierId": onboarding, "metadata": {"ideType": IDE_TYPE}});
    let started = std::time::Instant::now();
    loop {
        let state = post(ONBOARD_USER, token, &body, proxy)?;
        if state.get("done").and_then(Value::as_bool) == Some(true) {
            if let Some(project) = state
                .get("response")
                .and_then(project_of)
                .or_else(|| project_of(&state))
            {
                return Ok(Discovery {
                    project,
                    plan: plan.or_else(|| Some(onboarding.clone())),
                    tier: held,
                    refused,
                });
            }
            // The job reports a project the account carries, not one its reply carries; asking
            // again is the only way to tell "not yet" from "never".
            let after = post(LOAD_CODE_ASSIST, token, &metadata(), proxy)?;
            if let Some(project) = project_of(&after) {
                return Ok(Discovery {
                    project,
                    plan: plan_of(&after).or(plan),
                    tier: tier_of(&after).or(held),
                    refused: refused_of(&after),
                });
            }
            return Err(format!(
                "antigravity: the account onboarded as {onboarding} but named no Cloud Code \
                 project; loadCodeAssist answered {}",
                brief(&after)
            )
            .into());
        }
        if started.elapsed() > ONBOARD_DEADLINE {
            return Err(format!(
                "antigravity: creating a Cloud Code project took longer than 90 s; \
                 onboardUser last said {}",
                brief(&state)
            )
            .into());
        }
        sleep(POLL);
    }
}

fn metadata() -> Value {
    json!({"metadata": {"ideType": IDE_TYPE}})
}

pub(crate) fn project_of(value: &Value) -> Option<String> {
    let named = match value.get("cloudaicompanionProject")? {
        Value::String(id) => Some(id.clone()),
        Value::Object(map) => map.get("id").and_then(Value::as_str).map(str::to_owned),
        _ => None,
    };
    named.filter(|id| !id.is_empty())
}

fn plan_of(value: &Value) -> Option<String> {
    (value.pointer("/paidTier/name"))
        .or_else(|| value.pointer("/currentTier/name"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn tier_of(value: &Value) -> Option<String> {
    (value.pointer("/paidTier/id"))
        .or_else(|| value.pointer("/currentTier/id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// The tiers the host says this account may not use, and why. An account-level reason a model is
/// missing appears here and nowhere else.
fn refused_of(value: &Value) -> Vec<String> {
    (value
        .get("ineligibleTiers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten())
    .filter_map(|tier| {
        let reason = tier.get("reasonCode").and_then(Value::as_str)?;
        let id = tier.get("id").and_then(Value::as_str).unwrap_or("?");
        Some(format!("{id}: {reason}"))
    })
    .collect()
}

fn default_tier(value: &Value) -> String {
    (value
        .get("allowedTiers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|tier| tier.get("isDefault").and_then(Value::as_bool) == Some(true)))
    .and_then(|tier| tier.get("id"))
    .and_then(Value::as_str)
    .map(str::to_owned)
    .unwrap_or_else(|| FREE_TIER.to_owned())
}

fn post(url: &str, token: &str, body: &Value, proxy: Option<&ureq::Proxy>) -> Result<Value> {
    post_text(url, token, &body.to_string(), proxy)
}

fn post_text(url: &str, token: &str, body: &str, proxy: Option<&ureq::Proxy>) -> Result<Value> {
    let agent = if crate::mirror::mirrored(url) {
        crate::mirror::agent(proxy)
    } else {
        flow::http_agent(proxy)
    };
    let mut request = agent.post(url);
    for (name, value) in crate::clients::antigravity_headers(token) {
        request = request.set(name, &value);
    }
    let response = request.send_string(body);
    let text = match response {
        Ok(ok) => ok
            .into_string()
            .map_err(|error| format!("antigravity: {url}: {error}"))?,
        Err(ureq::Error::Status(code, response)) => {
            let body = response.into_string().unwrap_or_default();
            let body: String = body.chars().take(300).collect();
            return Err(format!("antigravity: {url}: status code {code}: {body}").into());
        }
        Err(error) => return Err(format!("antigravity: {url}: {error}").into()),
    };
    serde_json::from_str(&text).map_err(|error| format!("antigravity: {url}: {error}").into())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{default_tier, plan_of, project_of, refused_of, tier_of};

    #[test]
    fn a_project_answers_as_a_string_or_as_an_object() {
        assert_eq!(
            project_of(&json!({"cloudaicompanionProject": "yi-9f2c"})).as_deref(),
            Some("yi-9f2c")
        );
        assert_eq!(
            project_of(&json!({"cloudaicompanionProject": {"id": "yi-9f2c"}})).as_deref(),
            Some("yi-9f2c")
        );
        assert_eq!(project_of(&json!({"cloudaicompanionProject": ""})), None);
        assert_eq!(project_of(&json!({})), None);
    }

    #[test]
    fn the_plan_reads_the_paid_tier_before_the_current_one() {
        let loaded = json!({
            "currentTier": {"id": "free-tier", "name": "Free"},
            "paidTier": {"id": "g1-pro-tier", "name": "Google AI Pro"},
        });
        assert_eq!(plan_of(&loaded).as_deref(), Some("Google AI Pro"));
        assert_eq!(
            plan_of(&json!({"currentTier": {"name": "Free"}})).as_deref(),
            Some("Free")
        );
        assert_eq!(plan_of(&json!({})), None);
    }

    #[test]
    fn onboarding_takes_the_default_tier_and_falls_back_to_free() {
        let loaded = json!({"allowedTiers": [
            {"id": "legacy-tier", "isDefault": false},
            {"id": "standard-tier", "isDefault": true},
        ]});
        assert_eq!(default_tier(&loaded), "standard-tier");
        assert_eq!(default_tier(&json!({})), "free-tier");
    }

    #[test]
    fn the_tier_and_its_refusal_are_read_off_the_plan() {
        let loaded = json!({
            "paidTier": {"id": "g1-pro-tier", "name": "Google AI Pro"},
            "ineligibleTiers": [{"id": "standard-tier", "reasonCode": "UNSUPPORTED_CLIENT"}],
        });
        assert_eq!(tier_of(&loaded).as_deref(), Some("g1-pro-tier"));
        assert_eq!(
            refused_of(&loaded),
            vec!["standard-tier: UNSUPPORTED_CLIENT".to_owned()]
        );
        assert!(refused_of(&json!({})).is_empty());
        assert_eq!(tier_of(&json!({})), None);
    }

    #[test]
    fn the_session_bodies_are_the_bytes_agy_sent() {
        let (named, admin) = super::session_bodies("fake-project");
        assert_eq!(
            named,
            r#"{"cloudaicompanionProject":"fake-project", "metadata":{"ideType":"ANTIGRAVITY"}}"#
        );
        assert_eq!(admin, r#"{"project":"fake-project"}"#);
        assert_eq!(named.len(), 80);
        assert_eq!(admin.len(), 26);
    }
}
