//! `yi catalog`, and the background refresh a session starts (D128).

use crate::{Args, config, proxy_from_env, yi_ai_key};

pub(crate) fn refresh_hours(catalog: Option<&yi_types::config::CatalogConfig>) -> Option<u64> {
    if catalog.and_then(|c| c.enabled) == Some(false) {
        return None;
    }
    Some(
        catalog
            .and_then(|c| c.refresh_hours)
            .unwrap_or(yi_runtime::DEFAULT_REFRESH_HOURS),
    )
}

pub(crate) fn clock() -> std::time::SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_millis(yi_runtime::session_store::now_ms())
}

fn walled(provider: &str) -> Option<String> {
    let wall = yi_runtime::Wall::default();
    let workspace = std::env::current_dir().unwrap_or_default();
    [yi_runtime::MODELS_DEV.to_owned()]
        .into_iter()
        .chain(yi_runtime::catalog_list_url(provider))
        .filter_map(|target| target.parse::<yi_types::url::Url>().ok())
        .find_map(|url| wall.check_url(&url, &workspace))
}

fn refresh_targets(provider: &str) -> Vec<&str> {
    if !yi_runtime::CATALOG_PROVIDERS.contains(&provider) {
        return Vec::new();
    }
    let mut targets = vec![provider];
    if provider != "anthropic" {
        targets.push("anthropic");
    }
    targets
}

fn due_targets<'a>(
    provider: &'a str,
    dir: &std::path::Path,
    hours: u64,
    now: std::time::SystemTime,
    refused: impl Fn(&str) -> bool,
) -> Vec<&'a str> {
    refresh_targets(provider)
        .into_iter()
        .filter(|target| yi_runtime::catalog_is_stale(dir, target, hours, now) && !refused(target))
        .collect()
}

/// A refresh runs beside the session, never in it: the file it writes is read by the next
/// process, so a slow or failing fetch costs this turn nothing.
pub(crate) fn spawn_refresh(
    provider: &str,
    key: Option<&yi_runtime::auth::Secret>,
    proxy: Option<&yi_runtime::ProxyConfig>,
) {
    let Some(hours) = refresh_hours(config().catalog.as_ref()) else {
        return;
    };
    let Some(dir) = yi_runtime::catalog_cache_dir() else {
        return;
    };
    for target in due_targets(provider, dir, hours, clock(), |target| {
        walled(target).is_some()
    }) {
        let session = (target == provider).then(|| key.map(|secret| secret.expose().to_owned()));
        let target = target.to_owned();
        let proxy = proxy.cloned();
        let _the_next_session_tries = std::thread::Builder::new().spawn(move || {
            let key =
                session.unwrap_or_else(|| yi_ai_key(&target).map(|key| key.expose().to_owned()));
            let _next_session_reads_it =
                yi_runtime::refresh_catalog(dir, &target, key.as_deref(), proxy.as_ref());
        });
    }
}

pub(crate) fn run(args: &Args) -> i32 {
    let Some(dir) = yi_runtime::catalog_cache_dir() else {
        eprintln!("error: no HOME, so no ~/.yi/catalog");
        return 2;
    };
    let mut words = args.prompt.split_whitespace();
    let width = yi_runtime::CATALOG_PROVIDERS
        .iter()
        .map(|provider| provider.len())
        .max()
        .unwrap_or_default();
    match words.next() {
        None => {
            for provider in yi_runtime::CATALOG_PROVIDERS {
                let age = yi_runtime::catalog_age(dir, provider, clock()).map_or_else(
                    || "bundled only".to_owned(),
                    |age| format!("{}h old", age.as_secs() / 3600),
                );
                println!("{provider:<width$} {age}");
            }
            0
        }
        Some("refresh") => {
            let only = words.next();
            let proxy = match proxy_from_env() {
                Ok(proxy) => proxy,
                Err(message) => {
                    eprintln!("error: {message}");
                    return 2;
                }
            };
            let mut code = 0;
            for provider in yi_runtime::CATALOG_PROVIDERS {
                if only.is_some_and(|name| name != provider) {
                    continue;
                }
                // A provider with no list adapter is bundled by design; there is
                // nothing to fetch, and the run has not failed.
                if yi_runtime::catalog_list_url(provider).is_none()
                    && !yi_runtime::catalog_needs_credential(provider)
                {
                    println!("{provider:<width$} bundled only");
                    continue;
                }
                if let Some(refusal) = walled(provider) {
                    eprintln!("{provider:<width$} {refusal}");
                    code = 1;
                    continue;
                }
                let key = yi_ai_key(provider);
                if key.is_none() && yi_runtime::catalog_needs_credential(provider) {
                    println!("{provider:<width$} no credential (yi login {provider})");
                    continue;
                }
                match yi_runtime::refresh_catalog(
                    dir,
                    provider,
                    key.as_ref().map(|k| k.expose()),
                    proxy.as_ref(),
                ) {
                    Ok(count) => println!("{provider:<width$} {count} models"),
                    Err(error) => {
                        eprintln!("{provider:<width$} {error}");
                        code = 1;
                    }
                }
            }
            code
        }
        Some("usage") => {
            let mut wanted = "all";
            let mut as_json = args.json;
            for word in words {
                if word == "--json" {
                    as_json = true;
                } else if wanted == "all" {
                    wanted = word;
                }
            }
            let sections = match yi_runtime::quota_view::collect("", wanted) {
                Ok(sections) => sections,
                Err(error) => {
                    eprintln!("usage: yi catalog usage [provider|all] ({error})");
                    return 2;
                }
            };
            let (good, bad): (Vec<_>, Vec<_>) =
                sections.into_iter().partition(|(_, result)| result.is_ok());
            if as_json {
                println!("{}", usage_json(&good));
            } else if !good.is_empty() {
                println!(
                    "{}",
                    yi_runtime::quota_view::text(&good, yi_runtime::session_store::now_ms())
                );
            }
            for (_, result) in &bad {
                if let Err(error) = result {
                    eprintln!("error: {error}");
                }
            }
            i32::from(!bad.is_empty())
        }
        Some(other) => {
            eprintln!(
                "usage: yi catalog [refresh [provider] | usage [provider|all]] (not {other:?})"
            );
            2
        }
    }
}

fn usage_json(good: &[(String, Result<yi_runtime::quota::Quota, String>)]) -> serde_json::Value {
    serde_json::json!({
        "providers": good
            .iter()
            .filter_map(|(_, result)| result.as_ref().ok())
            .map(|quota| {
                serde_json::json!({
                    "provider": quota.provider,
                    "plan": quota.plan,
                    "project": quota.project,
                    "note": quota.note,
                    "groups": quota.groups.iter().map(|group| {
                        serde_json::json!({
                            "name": group.name,
                            "models": group.models,
                            "windows": group.windows.iter().map(|window| {
                                serde_json::json!({
                                    "label": window.label,
                                    "short": window.short,
                                    "used": window.used,
                                    "reset": window.reset,
                                })
                            }).collect::<Vec<_>>(),
                        })
                    }).collect::<Vec<_>>(),
                })
            })
            .collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::usage_json;

    #[test]
    fn usage_json_emits_provider_groups_and_windows() {
        let quota = yi_runtime::quota::Quota {
            provider: "antigravity".to_owned(),
            plan: Some("Google AI Pro".to_owned()),
            groups: vec![yi_runtime::quota::Group {
                name: "Gemini".to_owned(),
                models: Some("gemini-4-neon".to_owned()),
                windows: vec![yi_runtime::quota::Window {
                    label: "5-hour".to_owned(),
                    short: "5h".to_owned(),
                    used: 0.42,
                    reset: Some("2026-11-26T00:00:00Z".to_owned()),
                }],
            }],
            ..Default::default()
        };
        let rendered = usage_json(&[("antigravity".to_owned(), Ok(quota))]);
        assert_eq!(rendered["providers"][0]["provider"], "antigravity");
        assert_eq!(
            rendered["providers"][0]["groups"][0]["windows"][0]["short"],
            "5h"
        );
        assert_eq!(
            rendered["providers"][0]["groups"][0]["windows"][0]["used"],
            0.42
        );
    }

    #[test]
    fn a_session_on_another_listed_provider_still_refreshes_claude() {
        let targets = super::refresh_targets;
        assert_eq!(targets("openrouter"), ["openrouter", "anthropic"]);
        assert_eq!(targets("anthropic"), ["anthropic"]);
        assert!(targets("my-local-box").is_empty());
    }

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the staleness check is judged against the real clock, as the refresh itself is"
    )]
    fn a_session_on_another_provider_refreshes_a_stale_claude_catalog() {
        let dir = std::env::temp_dir().join(format!("yi-catalog-due-{}", std::process::id()));
        let now = std::time::SystemTime::now();
        assert_eq!(
            super::due_targets("openrouter", &dir, 24, now, |_| false),
            ["openrouter", "anthropic"]
        );
        assert_eq!(
            super::due_targets("openrouter", &dir, 24, now, |target| target == "anthropic"),
            ["openrouter"]
        );
        assert_eq!(
            super::due_targets("anthropic", &dir, 24, now, |_| false),
            ["anthropic"]
        );
    }
}
