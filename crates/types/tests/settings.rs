use serde_json::{Value, json};
use yi_types::config::{
    AdvisorConfig, AskConfig, BashConfig, BrowserConfig, CatalogConfig, CheckConfig,
    ClassifierConfig, ClaudeConfig, CompactionConfig, ConsoleConfig, EditConfig, HealthConfig,
    KernelConfig, LocalConfig, LspConfig, MailConfig, McpConfig, MemoryConfig, ModelRoles,
    NodeConfig, PermissionsConfig, PlanConfig, PlansConfig, RecapConfig, RelayConfig,
    RewriteConfig, RlmConfig, SandboxConfig, SkillsConfig, SpendConfig, TelemetryConfig,
    ThemeConfig, TuiConfig, UserConfig, WebSearchConfig, YiConfig,
};
use yi_types::lane::LanesConfig;
use yi_types::settings::{SettingKind, SettingRow, refusal, rows};

/// A pattern with no `..` unless the call writes one: a field added to the struct stops this compiling until it is named.
macro_rules! fields {
    ($ty:ident { $($field:ident),* , .. }) => {{
        let $ty { $($field: _),*, .. } = $ty::default();
        vec![$(stringify!($field)),*]
    }};
    ($ty:ident { $($field:ident),* $(,)? }) => {{
        let $ty { $($field: _),* } = $ty::default();
        vec![$(stringify!($field)),*]
    }};
}

fn camel(snake: &str) -> String {
    let mut parts = snake.split('_');
    let head = parts.next().unwrap_or_default().to_owned();
    parts.fold(head, |mut out, part| {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
        out
    })
}

fn leaves() -> Vec<String> {
    let top = fields!(UserConfig {
        model,
        thinking,
        prompt_cache_ttl,
        reasoning_summary,
        verbosity,
        output_encrypted_content,
        models,
        lsp,
        bash,
        plan,
        plans,
        mcp,
        kernel,
        edit,
        keys,
        console,
        tui,
        theme,
        lanes,
        catalog,
        telemetry,
        routing,
        rlm,
        spend,
        check,
        compaction,
        node,
        hosts,
        relay,
        skills,
        classifier,
        permissions,
        sandbox,
        mail,
        memory,
        open,
        browser,
        providers,
        web_search,
        rewrite,
        advisor,
        recap,
        ask,
        health,
        local,
        claude,
        yi,
    });
    let nested = [
        (
            "models",
            fields!(ModelRoles {
                primary,
                summarizer,
                advisor,
                classifier,
                selector,
                web_search,
                rewriter,
                suggester,
                recent
            }),
        ),
        ("web_search", fields!(WebSearchConfig { engine })),
        (
            "lsp",
            fields!(LspConfig {
                enabled,
                provider,
                max_servers,
                multi_server,
                apps,
                servers
            }),
        ),
        ("bash", fields!(BashConfig { auto_background_ms })),
        (
            "plan",
            fields!(PlanConfig {
                stale_reminder_turns
            }),
        ),
        ("plans", fields!(PlansConfig { dir })),
        (
            "mcp",
            fields!(McpConfig {
                enabled,
                token_store
            }),
        ),
        ("kernel", fields!(KernelConfig { prewarm })),
        ("edit", fields!(EditConfig { freeform_grammar })),
        (
            "console",
            fields!(ConsoleConfig {
                auto_side,
                auto_watch,
                sound,
                title_intro,
                title_weights,
                sidebar,
                project_order
            }),
        ),
        (
            "browser",
            fields!(BrowserConfig {
                path,
                engine,
                automation
            }),
        ),
        (
            "tui",
            fields!(TuiConfig {
                pace,
                follow,
                typos,
                complete,
                autocorrect,
                subagent_linger_s
            }),
        ),
        (
            "theme",
            fields!(ThemeConfig {
                dark,
                light,
                tool_color,
                call_color,
                result_color
            }),
        ),
        (
            "lanes",
            fields!(LanesConfig {
                enabled,
                slots,
                land
            }),
        ),
        (
            "catalog",
            fields!(CatalogConfig {
                enabled,
                refresh_hours
            }),
        ),
        ("health", fields!(HealthConfig { notice })),
        ("telemetry", fields!(TelemetryConfig { enabled })),
        ("rlm", fields!(RlmConfig { max_depth })),
        ("ask", fields!(AskConfig { wait_secs })),
        (
            "check",
            fields!(CheckConfig {
                gate,
                gate_budget_s
            }),
        ),
        (
            "spend",
            fields!(SpendConfig {
                alert_tokens,
                alert_usd,
                day_alert_usd
            }),
        ),
        ("compaction", fields!(CompactionConfig { at, reserve })),
        ("node", fields!(NodeConfig { slots, isolation })),
        ("skills", fields!(SkillsConfig { global, routing })),
        (
            "classifier",
            fields!(ClassifierConfig {
                url,
                timeout_ms,
                approve,
                approval,
                allow_at,
                allow_destructive_at,
                ask_at,
                ask_timeout_secs,
                screen_at,
                screen_max_chars,
                ..
            }),
        ),
        (
            "permissions",
            fields!(PermissionsConfig {
                mode,
                allow_write,
                allow
            }),
        ),
        (
            "sandbox",
            fields!(SandboxConfig {
                egress,
                host_recipes
            }),
        ),
        ("mail", fields!(MailConfig { hop_limit })),
        ("relay", fields!(RelayConfig { url, listen })),
        ("memory", fields!(MemoryConfig { import_claude })),
        ("advisor", fields!(AdvisorConfig { thinking })),
        (
            "rewrite",
            fields!(RewriteConfig {
                skill,
                length,
                thinking
            }),
        ),
        ("recap", fields!(RecapConfig { auto })),
        ("routing", vec!["order", "only"]),
        (
            "local",
            fields!(LocalConfig {
                auto_start,
                splash,
                llama_cpp,
                mlx
            }),
        ),
        (
            "claude",
            fields!(ClaudeConfig {
                org_uuid,
                login_hint,
                login_method
            }),
        ),
        ("yi", fields!(YiConfig { source })),
    ];
    top.into_iter()
        .flat_map(
            |field| match nested.iter().find(|(section, _)| *section == field) {
                Some((section, inner)) => inner
                    .iter()
                    .map(|leaf| format!("{}.{}", camel(section), camel(leaf)))
                    .collect(),
                None => vec![camel(field)],
            },
        )
        .collect()
}

fn sample(row: &SettingRow) -> Value {
    match &row.kind {
        SettingKind::Toggle => json!(true),
        SettingKind::Choice { options } => json!(options.first()),
        SettingKind::Number { min, .. } => min.clone().map_or(json!(1), Value::Number),
        SettingKind::Text => json!("english"),
        SettingKind::Model => json!("openrouter/z-ai/glm-5.3-flash"),
        SettingKind::List => json!(["one"]),
        SettingKind::Json if row.id == "open" => {
            json!([{"name": "zed", "command": ["zed", "{path}"]}])
        }
        SettingKind::Json if row.id == "sandbox.hostRecipes" => {
            json!([{"call": "just pr", "pin": ["justfile"]}])
        }
        SettingKind::Json if row.id == "lsp.servers" => {
            json!([{"name": "rust", "language": "Rust", "id": "rust", "extensions": ["rs"], "program": "rust-analyzer"}])
        }
        SettingKind::Json => json!({}),
        SettingKind::Other(_) => Value::Null,
    }
}

fn set(config: &mut Value, id: &str, value: Value) {
    let mut at = config;
    let mut keys = id.split('.').peekable();
    while let Some(key) = keys.next() {
        if keys.peek().is_none() {
            at[key] = value;
            return;
        }
        at = &mut at[key];
    }
}

/// The page shows everything in the config: a leaf with no row is a setting nobody can find, and
/// an engine block's own fields are leaves too, so each has its row.
#[test]
fn every_config_leaf_has_exactly_one_row() {
    let mut ids: Vec<String> = rows().into_iter().map(|row| row.id).collect();
    let mut want = leaves();
    for (_, key) in yi_types::config::LOCAL_ENGINES {
        for field in ["model", "port", "args"] {
            want.push(format!("local.{key}.{field}"));
        }
    }
    ids.sort();
    want.sort();
    assert_eq!(ids, want);
}

#[test]
fn follow_is_a_live_choice_with_page_as_the_unset_default() {
    let row = rows()
        .into_iter()
        .find(|row| row.id == "tui.follow")
        .expect("a tui.follow settings row");
    assert_eq!(row.applies, yi_types::settings::Applies::Live);
    assert_eq!(row.default, json!("page"));
    assert_eq!(
        row.kind,
        SettingKind::Choice {
            options: ["slide", "page", "still"].map(str::to_owned).to_vec()
        }
    );
}

#[test]
fn subagent_linger_is_a_console_restart_number() {
    let row = rows()
        .into_iter()
        .find(|row| row.id == "tui.subagentLingerS")
        .expect("a tui.subagentLingerS settings row");
    assert_eq!(row.applies, yi_types::settings::Applies::ConsoleRestart);
    assert_eq!(row.default, json!(20));
}

/// A row is only as good as the config it writes: every row's own sample, saved at its path,
/// must be a config the strict parse loads.
#[test]
fn every_row_saves_a_value_the_config_loads() -> Result<(), Box<dyn std::error::Error>> {
    let mut config = json!({});
    for row in rows() {
        let value = sample(&row);
        assert_eq!(
            refusal(&row, &value),
            None,
            "{} refused its own sample",
            row.id
        );
        set(&mut config, &row.id, value);
    }
    yi_types::config::parse(&config.to_string())?;
    Ok(())
}

#[test]
fn a_value_past_a_bound_or_of_the_wrong_type_is_refused_with_the_rule() -> Result<(), String> {
    let all = rows();
    let find = |id: &str| {
        all.iter()
            .find(|row| row.id == id)
            .ok_or(format!("no {id} row"))
    };
    let depth = find("rlm.maxDepth")?;
    assert_eq!(refusal(depth, &json!(3)), None);
    assert_eq!(
        refusal(depth, &json!(4)).as_deref(),
        Some("rlm.maxDepth takes at most 3")
    );
    assert_eq!(
        refusal(depth, &json!(1.5)).as_deref(),
        Some("rlm.maxDepth takes a whole number")
    );
    let mode = find("permissions.mode")?;
    assert_eq!(
        refusal(mode, &json!("never")).as_deref(),
        Some("permissions.mode takes one of auto, ask, yolo")
    );
    assert_eq!(refusal(mode, &Value::Null), None, "unset is always allowed");
    Ok(())
}

/// #1713: the third state ⌥b lands on is one the row takes and the strict parse loads.
#[test]
fn the_sidebar_row_takes_the_hidden_state_it_saves() -> Result<(), Box<dyn std::error::Error>> {
    let row = rows()
        .into_iter()
        .find(|row| row.id == "console.sidebar")
        .ok_or("no console.sidebar row")?;
    assert_eq!(refusal(&row, &json!("hidden")), None);
    assert_eq!(
        refusal(&row, &json!("wide")).as_deref(),
        Some("console.sidebar takes one of rail, full, hidden")
    );
    let (config, _) =
        yi_types::config::parse(&json!({"console": {"sidebar": "hidden"}}).to_string())?;
    assert_eq!(
        config.console.and_then(|console| console.sidebar),
        Some(yi_types::config::SidebarState::Hidden)
    );
    Ok(())
}

/// The sidebar's project order is a list of directories: the row takes one, refuses a bare string
/// or a list holding a non-string, and the strict config parse loads what the console saves.
#[test]
fn the_project_order_row_takes_a_list_of_directories_and_the_parse_loads_it()
-> Result<(), Box<dyn std::error::Error>> {
    let row = rows()
        .into_iter()
        .find(|row| row.id == "console.projectOrder")
        .ok_or("no console.projectOrder row")?;
    assert_eq!(refusal(&row, &json!(["/work/b", "/work/a"])), None);
    assert!(
        refusal(&row, &json!("/work/a")).is_some(),
        "a bare string was taken"
    );
    assert!(
        refusal(&row, &json!(["/work/a", 7])).is_some(),
        "a number in the list was taken"
    );
    let (config, _) = yi_types::config::parse(
        &json!({"console": {"projectOrder": ["/work/b", "/work/a"]}}).to_string(),
    )?;
    assert_eq!(
        config.console.and_then(|console| console.project_order),
        Some(vec!["/work/b".to_owned(), "/work/a".to_owned()])
    );
    Ok(())
}

#[test]
fn web_search_role_and_engine_load_from_config() -> Result<(), Box<dyn std::error::Error>> {
    let (config, _) = yi_types::config::parse(
        r#"{"models":{"webSearch":"openrouter/deepseek/deepseek-v4-flash"},"webSearch":{"engine":"exa"}}"#,
    )?;
    let roles = config.models.ok_or("missing model roles")?;
    assert_eq!(
        roles.web_search.as_deref(),
        Some("openrouter/deepseek/deepseek-v4-flash")
    );
    let search = config.web_search.ok_or("missing web search config")?;
    assert_eq!(search.engine.as_deref(), Some("exa"));
    Ok(())
}

/// Dies with the engine or automation rows offering a value the strict parse refuses, with
/// `agent-browser` spelled any other way, or with an unset engine not the row's `moli`.
#[test]
fn the_browser_rows_save_what_the_config_loads() -> Result<(), Box<dyn std::error::Error>> {
    let (config, _) = yi_types::config::parse(
        &json!({"browser": {"engine": "chrome", "automation": "agent-browser"}}).to_string(),
    )?;
    let browser = config.browser.ok_or("no browser section")?;
    assert_eq!(
        browser.engine,
        Some(yi_types::config::BrowserEngine::Chrome)
    );
    assert_eq!(
        browser.automation,
        Some(yi_types::config::BrowserAutomation::AgentBrowser)
    );
    let refused = yi_types::config::parse(&json!({"browser": {"engine": "webkit"}}).to_string());
    assert!(refused.is_err(), "an engine Yi cannot run was taken");
    let all = rows();
    let engine = all
        .iter()
        .find(|row| row.id == "browser.engine")
        .ok_or("no browser.engine row")?;
    assert_eq!(engine.default, json!("moli"));
    let (unset, _) = yi_types::config::parse("{}")?;
    let chosen = (unset.browser.and_then(|browser| browser.engine)).unwrap_or_default();
    assert_eq!(
        chosen,
        yi_types::config::BrowserEngine::Moli,
        "a config with no browser section runs another engine than its settings row says"
    );
    Ok(())
}

/// Every `local.*` engine row resolves to an engine, and each engine has its row: a rename on
/// one side would leave a Local row that installs and starts nothing.
#[test]
fn every_local_engine_has_its_settings_row() {
    let rows = yi_types::settings::rows();
    let engines: Vec<&str> = (rows.iter())
        .filter(|row| row.tab == "Local" && row.id != "local.autoStart")
        .filter_map(|row| yi_types::config::local_engine_of(&row.id))
        .collect();
    let named: Vec<&str> = yi_types::config::LOCAL_ENGINES
        .iter()
        .map(|(name, _)| *name)
        .collect();
    assert_eq!(engines, named);
}

/// Every leaf of an engine's block has its own row: a port or a flag reachable only from
/// config.json is a setting the settings page cannot change.
#[test]
fn every_local_engine_leaf_has_its_settings_row() {
    let ids: Vec<String> = yi_types::settings::rows()
        .into_iter()
        .map(|row| row.id)
        .collect();
    let mut missing = Vec::new();
    for (_, key) in yi_types::config::LOCAL_ENGINES {
        for field in ["model", "port", "args"] {
            let id = format!("local.{key}.{field}");
            if !ids.contains(&id) {
                missing.push(id);
            }
        }
    }
    assert!(missing.is_empty(), "no row for {missing:?}");
}

#[test]
fn providers_with_secrets_are_not_editable_in_the_pane() {
    assert!(!yi_types::settings::pane_edits("providers"));
}

#[test]
fn the_unset_roles_notice_names_each_role_and_what_stays_off_and_is_silent_when_none() {
    use yi_types::settings::unset_roles_notice;
    assert_eq!(unset_roles_notice(&[]), None);
    let said = unset_roles_notice(&["models.suggester", "models.selector"]).unwrap_or_default();
    assert!(said.contains("suggester (no next-prompt line)"), "{said}");
    assert!(
        said.contains("selector (cut bash output is not narrowed)"),
        "{said}"
    );
    assert!(said.contains("Settings > Models"), "{said}");
}

#[test]
fn every_role_the_page_flags_is_a_model_row() {
    let all = rows();
    for (id, _) in yi_types::settings::OFF_WHEN_UNSET {
        let row = all.iter().find(|row| row.id == id);
        assert!(
            row.is_some_and(|row| row.kind == SettingKind::Model),
            "{id} is not a model row"
        );
    }
}
