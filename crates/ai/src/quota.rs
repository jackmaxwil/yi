//! What a subscription provider says is left: per window the fraction used and when it resets,
//! grouped as the provider groups its models. A provider joins by one row in `SOURCES`.

use serde_json::Value;

use crate::request::ProxyConfig;

const SUMMARY_URL: &str =
    "https://daily-cloudcode-pa.googleapis.com/v1internal:retrieveUserQuotaSummary";
const ANTHROPIC_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const BAR_CELLS: usize = 20;

pub struct Ctx<'a> {
    pub key: &'a str,
    pub oauth: bool,
    pub proxy: Option<&'a ProxyConfig>,
    pub detail: bool,
}

struct Source {
    provider: &'static str,
    fetch: fn(&Ctx) -> Result<Quota, String>,
}

const SOURCES: [Source; 3] = [
    Source {
        provider: "anthropic",
        fetch: anthropic,
    },
    Source {
        provider: "antigravity",
        fetch: antigravity,
    },
    Source {
        provider: "kimi",
        fetch: kimi,
    },
];

#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub label: String,
    pub short: String,
    pub used: f64,
    pub reset: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub name: String,
    pub models: Option<String>,
    pub windows: Vec<Window>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Quota {
    pub provider: String,
    pub plan: Option<String>,
    pub project: Option<String>,
    pub groups: Vec<Group>,
    pub note: Option<String>,
}

pub fn providers() -> impl Iterator<Item = &'static str> {
    SOURCES.iter().map(|source| source.provider)
}

pub fn supports(provider: &str) -> bool {
    providers().any(|known| known == provider)
}

pub fn fetch(provider: &str, ctx: &Ctx) -> Result<Quota, String> {
    let source = SOURCES
        .iter()
        .find(|source| source.provider == provider)
        .ok_or_else(|| format!("{provider} reports no quota"))?;
    let mut quota = (source.fetch)(ctx)?;
    quota.provider = provider.to_owned();
    Ok(quota)
}

fn anthropic(ctx: &Ctx) -> Result<Quota, String> {
    if !ctx.oauth {
        return Err(
            "anthropic: quota belongs to a Claude subscription and this login is an API key; run: yi login claude"
                .to_owned(),
        );
    }
    let (name, value) = yi_oauth::claude::BETA_HEADER;
    let payload = crate::request::get_json(
        ANTHROPIC_URL,
        &[
            ("authorization", format!("Bearer {}", ctx.key)),
            (name, value.to_owned()),
        ],
        ctx.proxy,
        crate::refresh::CAP_BYTES,
    )?;
    from_anthropic(&payload)
}

fn antigravity(ctx: &Ctx) -> Result<Quota, String> {
    let payload = crate::request::post_json(
        SUMMARY_URL,
        &[
            ("authorization", format!("Bearer {}", ctx.key)),
            ("user-agent", yi_oauth::antigravity::user_agent()),
        ],
        "{}",
        ctx.proxy,
        crate::refresh::CAP_BYTES,
        crate::request::DEFAULT_READ_TIMEOUT,
    )
    .map_err(|error| error.to_string())?;
    let mut quota = from_summary(&payload)?;
    if ctx.detail {
        let agent = ctx
            .proxy
            .and_then(|config| config.proxy_for("cloudcode-pa.googleapis.com"));
        if let Ok(account) = yi_oauth::antigravity::describe(ctx.key, agent) {
            quota.project = Some(account.project);
            quota.plan = account.plan.map(|name| match account.tier {
                Some(tier) => format!("{name} ({tier})"),
                None => name,
            });
        }
    }
    Ok(quota)
}

fn kimi(ctx: &Ctx) -> Result<Quota, String> {
    from_kimi(&crate::kimi::usages(ctx.key, ctx.proxy)?)
}

fn percent_window(
    label: impl Into<String>,
    short: impl Into<String>,
    percent: f64,
    reset: Option<&Value>,
) -> Option<Window> {
    percent.is_finite().then(|| Window {
        label: label.into(),
        short: short.into(),
        used: (percent / 100.0).clamp(0.0, 1.0),
        reset: reset.and_then(Value::as_str).map(str::to_owned),
    })
}

fn from_anthropic(payload: &Value) -> Result<Quota, String> {
    let mut windows: Vec<Window> = payload
        .get("limits")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(anthropic_limit)
        .collect();
    if windows.is_empty() {
        windows = [
            ("five_hour", "5-hour", "5h"),
            ("seven_day", "weekly", "wk"),
            ("seven_day_opus", "weekly Opus", "opus wk"),
            ("seven_day_sonnet", "weekly Sonnet", "sonnet wk"),
        ]
        .into_iter()
        .filter_map(|(key, label, short)| {
            let bucket = payload.get(key).filter(|bucket| bucket.is_object())?;
            percent_window(
                label,
                short,
                bucket.get("utilization")?.as_f64()?,
                bucket.get("resets_at"),
            )
        })
        .collect();
    }
    if windows.is_empty() {
        return Err("anthropic: the account reported no usage window".to_owned());
    }
    windows.sort_by(|a, b| a.reset.cmp(&b.reset));
    let note = payload
        .get("extra_usage")
        .filter(|extra| extra.get("is_enabled").and_then(Value::as_bool) == Some(true))
        .and_then(|extra| {
            let used = extra.get("used_credits")?.as_f64()?;
            let limit = extra.get("monthly_limit")?.as_f64()?;
            Some(format!(
                "Extra usage: {used:.2} of {limit:.2} credits this month"
            ))
        });
    Ok(Quota {
        groups: vec![Group {
            name: "Claude subscription".to_owned(),
            models: None,
            windows,
        }],
        note,
        ..Quota::default()
    })
}

fn anthropic_limit(limit: &Value) -> Option<Window> {
    let percent = limit.get("percent").and_then(Value::as_f64)?;
    let (label, short) = match limit.get("kind").and_then(Value::as_str)? {
        "session" => ("5-hour".to_owned(), "5h".to_owned()),
        "weekly_all" => ("weekly".to_owned(), "wk".to_owned()),
        "weekly_scoped" => {
            let name = limit
                .pointer("/scope/model/display_name")
                .and_then(Value::as_str)
                .unwrap_or("scoped");
            (
                format!("weekly {name}"),
                format!("{} wk", name.to_lowercase()),
            )
        }
        _ => return None,
    };
    percent_window(label, short, percent, limit.get("resets_at"))
}

fn from_summary(payload: &Value) -> Result<Quota, String> {
    let groups: Vec<Group> = payload
        .get("groups")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|group| {
            let mut windows: Vec<Window> = group
                .get("buckets")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(window_of)
                .collect();
            windows.sort_by(|a, b| a.reset.cmp(&b.reset));
            (!windows.is_empty()).then(|| Group {
                name: group
                    .get("displayName")
                    .and_then(Value::as_str)
                    .unwrap_or("Models")
                    .to_owned(),
                models: group
                    .get("description")
                    .and_then(Value::as_str)
                    .map(|text| {
                        text.strip_prefix("Models within this group: ")
                            .unwrap_or(text)
                            .to_owned()
                    }),
                windows,
            })
        })
        .collect();
    if groups.is_empty() {
        return Err("antigravity: the host reported no quota groups".to_owned());
    }
    Ok(Quota {
        groups,
        note: payload
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_owned),
        ..Quota::default()
    })
}

fn window_of(bucket: &Value) -> Option<Window> {
    let left = bucket.get("remainingFraction").and_then(Value::as_f64)?;
    let (label, short) = match bucket.get("window").and_then(Value::as_str) {
        Some("5h") => ("5-hour", "5h"),
        Some("weekly") => ("weekly", "wk"),
        Some(other) => (other, other),
        None => ("window", "?"),
    };
    Some(Window {
        label: label.to_owned(),
        short: short.to_owned(),
        used: (1.0 - left).clamp(0.0, 1.0),
        reset: bucket
            .get("resetTime")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

fn from_kimi(line: &Value) -> Result<Quota, String> {
    let mut windows: Vec<Window> = line
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, entry)| {
            let used = entry.get("used").and_then(Value::as_f64)?;
            let (label, short) = match name.as_str() {
                "5h" => ("5-hour", "5h"),
                "7d" => ("7-day", "7d"),
                "month_total" => ("monthly total", "mo"),
                "month_code" => ("monthly code", "mo code"),
                other => (other, other),
            };
            Some(Window {
                label: label.to_owned(),
                short: short.to_owned(),
                used: used.clamp(0.0, 1.0),
                reset: entry
                    .get("reset")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect();
    if windows.is_empty() {
        return Err("kimi: the account reported no usage window".to_owned());
    }
    windows.sort_by(|a, b| a.reset.cmp(&b.reset));
    Ok(Quota {
        groups: vec![Group {
            name: "Kimi".to_owned(),
            models: None,
            windows,
        }],
        ..Quota::default()
    })
}

impl Quota {
    /// The fullest window among the groups that serve `model_name`, or among every group when
    /// the provider names none: the one that will stop you first.
    pub fn binding(&self, model_name: &str) -> Option<&Window> {
        let stem = model_name.split(" (").next().unwrap_or(model_name);
        let serving: Vec<&Group> = self
            .groups
            .iter()
            .filter(|group| {
                !stem.is_empty() && group.models.as_deref().is_some_and(|m| m.contains(stem))
            })
            .collect();
        let pool = if serving.is_empty() {
            self.groups.iter().collect()
        } else {
            serving
        };
        pool.into_iter()
            .flat_map(|group| &group.windows)
            .max_by(|a, b| a.used.total_cmp(&b.used))
    }

    /// Rows that read the same in a terminal, a notice and a log: every row starts at column
    /// zero, because a notice trims its rows.
    pub fn plain(&self, when: &dyn Fn(&str) -> String) -> Vec<String> {
        let mut head = self.provider.clone();
        if let Some(plan) = &self.plan {
            head.push_str(&format!(" · {plan}"));
        }
        if let Some(project) = &self.project {
            head.push_str(&format!(" · project {project}"));
        }
        let mut rows = vec![head];
        for group in &self.groups {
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
                    bar(window.used),
                    percent(window.used)
                ));
            }
        }
        if let Some(note) = &self.note {
            rows.push(note.clone());
        }
        rows
    }
}

/// `<1%` for a window that is used but rounds to nothing, so a started window never reads as 0.
pub fn percent(used: f64) -> String {
    let whole = (used * 100.0).round();
    if whole < 1.0 && used > 0.0 {
        "<1%".to_owned()
    } else {
        format!("{whole:.0}%")
    }
}

pub fn bar(used: f64) -> String {
    bar_of(used, BAR_CELLS)
}

pub fn bar_of(used: f64, cells: usize) -> String {
    let filled = ((used * cells as f64).round() as usize).min(cells);
    format!(
        "{}{}",
        "█".repeat(filled),
        "░".repeat(cells.saturating_sub(filled))
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn live_summary() -> Value {
        json!({
            "groups": [
                {
                    "buckets": [
                        {"bucketId": "gemini-weekly", "displayName": "Weekly Limit Remaining",
                         "window": "weekly", "resetTime": "2026-12-02T20:15:07Z",
                         "remainingFraction": 0.9810303},
                        {"bucketId": "gemini-5h", "displayName": "Five Hour Limit Remaining",
                         "window": "5h", "resetTime": "2026-11-26T01:15:07Z",
                         "remainingFraction": 0.9441211}
                    ],
                    "displayName": "Gemini Models",
                    "description": "Models within this group: Gemini 4 Neon, Gemini 4 Carbon, Gemini 4 Argon, Gemini 4 Hydrogen, Gemini 3.8 Flash"
                },
                {
                    "buckets": [
                        {"bucketId": "3p-weekly", "window": "weekly",
                         "resetTime": "2026-12-02T20:34:43Z", "remainingFraction": 1},
                        {"bucketId": "3p-5h", "window": "5h",
                         "resetTime": "2026-11-26T01:34:43Z", "remainingFraction": 1}
                    ],
                    "displayName": "Claude and GPT models",
                    "description": "Models within this group: Claude Opus 5.5, Claude Sonnet 5.5, GPT-OSS 120B"
                }
            ],
            "description": "Within each group, models share a weekly limit and a 5-hour limit."
        })
    }

    #[test]
    fn the_hosts_groups_become_windows_soonest_reset_first() -> Result<(), String> {
        let quota = from_summary(&live_summary())?;
        assert_eq!(quota.groups.len(), 2);
        let gemini = &quota.groups[0];
        assert_eq!(gemini.name, "Gemini Models");
        assert!(
            gemini
                .models
                .as_deref()
                .is_some_and(|text| text.starts_with("Gemini 4 Neon,"))
        );
        let labels: Vec<&str> = gemini.windows.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(labels, ["5-hour", "weekly"]);
        assert!((gemini.windows[0].used - 0.0558789).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn the_binding_window_is_the_fullest_one_of_the_group_serving_the_model() -> Result<(), String>
    {
        let quota = from_summary(&live_summary())?;
        let neon = quota.binding("Gemini 4 Neon (High)").ok_or("no window")?;
        assert_eq!(neon.short, "5h");
        assert_eq!(percent(neon.used), "6%");
        let claude = quota.binding("Claude Opus 5.5 (High)").ok_or("no window")?;
        assert_eq!(percent(claude.used), "0%");
        let any = quota.binding("something-new").ok_or("no window")?;
        assert_eq!(percent(any.used), "6%");
        Ok(())
    }

    #[test]
    fn a_started_window_never_reads_as_zero() {
        assert_eq!(percent(0.0), "0%");
        assert_eq!(percent(0.003), "<1%");
        assert_eq!(percent(0.056), "6%");
        assert_eq!(percent(1.0), "100%");
    }

    #[test]
    fn the_bar_is_twenty_cells_and_never_overflows() {
        assert_eq!(bar(0.0).chars().count(), 20);
        assert_eq!(bar(1.0), "█".repeat(20));
        assert_eq!(bar(7.0).chars().count(), 20);
        assert_eq!(bar(0.5), format!("{}{}", "█".repeat(10), "░".repeat(10)));
    }

    #[test]
    fn kimi_windows_read_from_its_usage_line() -> Result<(), String> {
        let quota = from_kimi(&json!({
            "7d": {"used": 0.25, "reset": "2026-12-01T19:49:02Z"},
            "5h": {"used": 0.0, "reset": "2026-11-25T23:49:02Z"}
        }))?;
        let shorts: Vec<&str> = quota.groups[0]
            .windows
            .iter()
            .map(|w| w.short.as_str())
            .collect();
        assert_eq!(shorts, ["5h", "7d"]);
        assert!(from_kimi(&json!({})).is_err());
        Ok(())
    }

    #[test]
    fn the_flat_claude_buckets_read_and_a_null_one_is_skipped() -> Result<(), String> {
        let quota = from_anthropic(&json!({
            "five_hour": {"utilization": 6.0, "resets_at": "2026-04-08T18:59:59Z"},
            "seven_day": {"utilization": 35.0, "resets_at": "2026-04-14T16:59:59Z"},
            "seven_day_opus": {"utilization": 12.0, "resets_at": "2026-04-14T17:59:59Z"},
            "seven_day_sonnet": null,
            "extra_usage": {"is_enabled": true, "monthly_limit": 100.0, "used_credits": 12.5,
                            "utilization": 12.5}
        }))?;
        let windows = &quota.groups[0].windows;
        let shorts: Vec<&str> = windows.iter().map(|w| w.short.as_str()).collect();
        assert_eq!(shorts, ["5h", "wk", "opus wk"]);
        assert_eq!(percent(windows[1].used), "35%");
        assert_eq!(
            quota.note.as_deref(),
            Some("Extra usage: 12.50 of 100.00 credits this month")
        );
        Ok(())
    }

    #[test]
    fn the_claude_limits_array_wins_and_names_a_scoped_model() -> Result<(), String> {
        let quota = from_anthropic(&json!({
            "five_hour": {"utilization": 99.0, "resets_at": "2026-07-15T09:29:59Z"},
            "limits": [
                {"kind": "weekly_scoped", "percent": 44, "resets_at": "2026-07-18T18:59:59Z",
                 "scope": {"model": {"display_name": "Fable"}}},
                {"kind": "session", "percent": 27.5, "resets_at": "2026-07-15T09:29:59Z"},
                {"kind": "something_new", "percent": 1}
            ]
        }))?;
        let windows = &quota.groups[0].windows;
        let labels: Vec<&str> = windows.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(labels, ["5-hour", "weekly Fable"]);
        assert_eq!(percent(windows[0].used), "28%");
        assert!(from_anthropic(&json!({})).is_err());
        Ok(())
    }

    #[test]
    fn an_api_key_login_is_refused_for_claude_without_a_request() {
        let ctx = Ctx {
            key: "sk-ant-api",
            oauth: false,
            proxy: None,
            detail: false,
        };
        let error = fetch("anthropic", &ctx).err().unwrap_or_default();
        assert!(error.contains("yi login claude"), "{error}");
        assert!(fetch("openrouter", &ctx).is_err());
    }

    #[test]
    fn every_source_is_listed_and_unknown_providers_are_not() {
        let known: Vec<&str> = providers().collect();
        assert_eq!(known, ["anthropic", "antigravity", "kimi"]);
        assert!(supports("kimi") && !supports("openai"));
    }

    #[test]
    fn the_plain_report_starts_every_row_at_column_zero() -> Result<(), String> {
        let mut quota = from_summary(&live_summary())?;
        quota.provider = "antigravity".to_owned();
        quota.plan = Some("Google AI Pro (g1-pro-tier)".to_owned());
        let rows = quota.plain(&|iso| format!("at {iso}"));
        assert!(rows[0].starts_with("antigravity · Google AI Pro (g1-pro-tier)"));
        assert!(rows.iter().all(|row| !row.starts_with(' ')));
        let text = rows.join("\n");
        assert!(text.contains("5-hour"));
        assert!(text.contains("resets at 2026-11-26T01:15:07Z"));
        assert!(text.contains("Claude and GPT models · Claude Opus 5.5"));
        Ok(())
    }

    #[test]
    fn a_reply_with_no_groups_is_an_error_not_an_empty_report() {
        assert!(from_summary(&json!({"groups": []})).is_err());
        assert!(from_summary(&json!({})).is_err());
    }
}
