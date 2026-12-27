//! Subscription quota for a host: the session's provider or every provider with a login. The TUI
//! draws the sections itself; every other host prints them through `/quota`.

use yi_ai::auth::AuthKind;
use yi_ai::quota::{Ctx, Quota, providers, supports};
use yi_ai::request::ProxyConfig;
use yi_types::acp_app::{AcpQuota, AcpQuotaGroup, AcpQuotaWindow};

pub type Section = (String, Result<Quota, String>);

fn names() -> String {
    providers().collect::<Vec<_>>().join(", ")
}

/// `""` is `current`, `all` every provider with a login, anything else one named provider.
pub fn wanted(current: &str, args: &str) -> Result<Vec<String>, String> {
    match args.trim() {
        "" if supports(current) => Ok(vec![current.to_owned()]),
        "" => Err(format!(
            "{current} has no subscription quota; `all` shows every login that has one ({})",
            names()
        )),
        "all" => {
            let logged: Vec<String> = providers()
                .filter(|provider| yi_ai::auth::has_credential(provider))
                .map(str::to_owned)
                .collect();
            if logged.is_empty() {
                Err(format!(
                    "no provider with a quota is logged in ({})",
                    names()
                ))
            } else {
                Ok(logged)
            }
        }
        other if supports(other) => Ok(vec![other.to_owned()]),
        other => Err(format!(
            "{other} has no subscription quota (providers: {})",
            names()
        )),
    }
}

fn fetch_one(provider: &str, proxy: Option<&ProxyConfig>, detail: bool) -> Result<Quota, String> {
    let resolved = yi_ai::auth::resolve_with_proxy(provider, proxy)
        .ok_or_else(|| yi_ai::auth::missing_message(provider))?;
    yi_ai::quota::fetch(
        provider,
        &Ctx {
            key: resolved.secret.expose(),
            oauth: resolved.kind == AuthKind::Oauth,
            proxy,
            detail,
        },
    )
}

/// The light read behind the status row: no plan or project, one request.
pub fn gauge(provider: &str) -> Result<Quota, String> {
    fetch_one(provider, crate::proxy_from_env()?.as_ref(), false)
}

/// One section per wanted provider, in `providers()` order; a provider that fails is its own
/// error section and never hides the others.
pub fn collect(current: &str, args: &str) -> Result<Vec<Section>, String> {
    let wanted = wanted(current, args)?;
    let proxy = crate::proxy_from_env()?;
    Ok(wanted
        .into_iter()
        .map(|provider| {
            let result = fetch_one(&provider, proxy.as_ref(), true);
            (provider, result)
        })
        .collect())
}

fn plain(quota: &Quota, when: &dyn Fn(&str) -> String) -> Vec<String> {
    let mut head = quota.provider.clone();
    for part in [("", &quota.plan), ("project ", &quota.project)] {
        if let (prefix, Some(value)) = part {
            head.push_str(&format!(" · {prefix}{value}"));
        }
    }
    let mut rows = vec![head];
    for group in &quota.groups {
        rows.push(match &group.models {
            Some(models) => format!("{} · {models}", group.name),
            None => group.name.clone(),
        });
        for window in &group.windows {
            let reset = window
                .reset
                .as_deref()
                .map_or(String::new(), |iso| format!(" · resets {}", when(iso)));
            rows.push(format!(
                "{:<13} {} {:>4} used{reset}",
                window.label,
                yi_ai::quota::bar(window.used),
                yi_ai::quota::percent(window.used)
            ));
        }
    }
    rows.extend(quota.note.clone());
    rows
}

pub fn text(sections: &[Section], now_ms: u64) -> String {
    let when = |iso: &str| crate::schedule::reset_label(iso, now_ms);
    sections
        .iter()
        .map(|(provider, result)| match result {
            Ok(quota) => plain(quota, &when).join("\n"),
            Err(error) => format!("{provider}\n{error}"),
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The same sections as data, for a host that draws them itself.
pub fn rows(sections: Vec<Section>, now_ms: u64) -> Vec<AcpQuota> {
    let window = |window: yi_ai::quota::Window| AcpQuotaWindow {
        percent: yi_ai::quota::percent(window.used),
        used: serde_json::Number::from_f64(window.used).unwrap_or(0.into()),
        label: window.label,
        resets: (window.reset).map(|iso| crate::schedule::reset_label(&iso, now_ms)),
        extra: Default::default(),
    };
    let group = |group: yi_ai::quota::Group| AcpQuotaGroup {
        name: group.name,
        models: group.models,
        windows: group.windows.into_iter().map(window).collect(),
        extra: Default::default(),
    };
    let section = |(provider, read): Section| match read {
        Ok(quota) => AcpQuota {
            provider,
            plan: quota.plan,
            project: quota.project,
            groups: quota.groups.into_iter().map(group).collect(),
            note: quota.note,
            ..AcpQuota::default()
        },
        Err(error) => AcpQuota {
            provider,
            error: Some(error),
            ..AcpQuota::default()
        },
    };
    sections.into_iter().map(section).collect()
}

pub fn verb(session: &crate::AgentSession, args: &str) -> String {
    match collect(&session.model().provider, args) {
        Ok(sections) => text(&sections, yi_session::now_ms()),
        Err(error) => format!("/quota: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_provider_with_a_source_is_wanted_and_one_without_is_refused() {
        assert_eq!(wanted("openrouter", "kimi"), Ok(vec!["kimi".to_owned()]));
        let refused = wanted("openrouter", "openai").err().unwrap_or_default();
        assert!(
            refused.contains("anthropic, antigravity, kimi"),
            "{refused}"
        );
    }

    #[test]
    fn the_session_provider_is_the_default_and_a_quotaless_one_says_where_to_look() {
        assert_eq!(
            wanted("antigravity", ""),
            Ok(vec!["antigravity".to_owned()])
        );
        let refused = wanted("openrouter", "").err().unwrap_or_default();
        assert!(refused.contains("`all`"), "{refused}");
    }

    #[test]
    fn an_error_section_names_its_provider_and_the_others_still_print() {
        let sections: Vec<Section> = vec![
            (
                "kimi".to_owned(),
                Err("no credential for provider kimi".to_owned()),
            ),
            (
                "antigravity".to_owned(),
                Ok(Quota {
                    provider: "antigravity".to_owned(),
                    ..Quota::default()
                }),
            ),
        ];
        let rendered = text(&sections, 0);
        assert!(rendered.starts_with("kimi\nno credential for provider kimi"));
        assert!(rendered.contains("\n\nantigravity"));
    }

    #[test]
    fn a_reset_reads_as_a_span_and_a_local_clock() {
        let now = 1_795_652_000_000;
        let label = crate::schedule::reset_label("2026-11-26T01:15:07Z", now);
        assert!(label.starts_with("in "), "{label}");
        assert!(label.contains(" · 2026-11-2"), "{label}");
        assert!(
            crate::schedule::reset_label("2026-11-26T01:15:07Z", u64::MAX).starts_with("due · ")
        );
        assert_eq!(
            crate::schedule::reset_label("not a time", now),
            "not a time"
        );
    }
}
