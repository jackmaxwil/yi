use serde::{Deserialize, Serialize};

/// Design §5 model roles. Each role names a `provider/id`. An unset summarizer falls back to the
/// primary; the advisor, auto reviewer and classifier do nothing until a role names them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelRoles {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summarizer: Option<String>,
    /// Naming this role is what turns the LLM reviewer on (D28/D50: the
    /// advisor observes and says nothing until a model role names it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub advisor: Option<String>,
    /// Naming a checkpoint (`english`) turns on the local `classifier` sidecar; unset, nothing
    /// is constructed. It is never a chat model, so it never falls back to the primary.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub classifier: Option<String>,
    /// Naming a model turns on line selection: after the reducer cuts a bash output, it picks
    /// the line ranges of the full output that explain it. Unset, nothing is asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selector: Option<String>,
    /// Search's separate OpenRouter completion; unset uses Yi's built-in search model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web_search: Option<String>,
    /// Naming a model turns on prompt rewriting: the composer's draft is restated by it and
    /// shown before it is sent. Unset, nothing is built and no control is drawn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rewriter: Option<String>,
    /// Naming a model turns on next-prompt suggestions: after a turn ends and the user is idle,
    /// it proposes one line for the empty composer. Unset, nothing is built and nothing is shown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggester: Option<String>,
    /// Not a role: the `provider/id` the pickers list first and rank higher, newest first. The
    /// TUI writes it as models are picked; editing it reorders `/model`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recent: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LspConfig {
    pub enabled: Option<bool>,
    pub provider: Option<LspProvider>,
    pub trust: Option<LspTrust>,
    pub max_servers: Option<usize>,
    pub multi_server: Option<bool>,
    /// The apps' language help, on unless `false`; `enabled` is the model's tool.
    pub apps: Option<bool>,
    pub servers: Option<Vec<LspServerConfig>>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LspServerConfig {
    pub name: String,
    pub language: String,
    pub id: String,
    pub extensions: Vec<String>,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub inherit: Vec<String>,
    #[serde(default)]
    pub quiescent: bool,
    #[serde(default)]
    pub offline: std::collections::BTreeMap<String, String>,
    pub options: Option<serde_json::Value>,
    pub restricted_options: Option<serde_json::Value>,
    pub convenient_options: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LspProvider {
    Ripwire,
    Lsp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LspTrust {
    Restricted,
    Convenient,
}

/// `~/.yi/config.json` is the whole user surface. Config is not durable state, so §20's
/// unknown-data rule does not apply: an unknown key is a typo to name, not a field to preserve.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UserConfig {
    pub lsp: Option<LspConfig>,
    pub model: Option<String>,
    pub thinking: Option<crate::model::Effort>,
    pub prompt_cache_ttl: Option<String>,
    pub reasoning_summary: Option<String>,
    pub verbosity: Option<String>,
    pub output_encrypted_content: Option<bool>,
    pub models: Option<ModelRoles>,
    pub web_search: Option<WebSearchConfig>,
    pub bash: Option<BashConfig>,
    pub plan: Option<PlanConfig>,
    pub plans: Option<PlansConfig>,
    pub mcp: Option<McpConfig>,
    pub kernel: Option<KernelConfig>,
    pub edit: Option<EditConfig>,
    pub keys: Option<std::collections::BTreeMap<String, String>>,
    pub console: Option<ConsoleConfig>,
    pub tui: Option<TuiConfig>,
    pub theme: Option<ThemeConfig>,
    pub lanes: Option<crate::lane::LanesConfig>,
    pub catalog: Option<CatalogConfig>,
    pub telemetry: Option<TelemetryConfig>,
    /// `routing`: OpenRouter's `provider` object, sent verbatim; absent, no object is sent and
    /// OpenRouter routes by its own ranking. A schema request adds `require_parameters`.
    pub routing: Option<serde_json::Value>,
    /// `rlm.maxDepth`, how deep a family may nest (default 1, ceiling 3) (D165).
    pub rlm: Option<RlmConfig>,
    pub spend: Option<SpendConfig>,
    pub check: Option<CheckConfig>,
    pub compaction: Option<CompactionConfig>,
    pub node: Option<NodeConfig>,
    /// `hosts`: other machines' daemons by name, each reached over ssh or paired through the relay.
    pub hosts: Option<std::collections::BTreeMap<String, HostConfig>>,
    pub relay: Option<RelayConfig>,
    pub skills: Option<SkillsConfig>,
    pub classifier: Option<ClassifierConfig>,
    pub permissions: Option<PermissionsConfig>,
    pub sandbox: Option<SandboxConfig>,
    pub mail: Option<MailConfig>,
    /// `memory.importClaude`: import the Claude Code memories of this working directory and
    /// the user-level one into the stores at session start; on unless set false.
    pub memory: Option<MemoryConfig>,
    /// `open`: the apps a console message's Open in submenu lists, each a name and a command
    /// whose `{path}` argument is the message saved as markdown; absent, the submenu is too.
    pub open: Option<Vec<OpenApp>>,
    pub browser: Option<BrowserConfig>,
    /// `providers`: endpoints the user declares, each speaking one API, addressed `<id>/<model>`.
    pub providers: Option<Providers>,
    pub rewrite: Option<RewriteConfig>,
    pub recap: Option<RecapConfig>,
    pub health: Option<HealthConfig>,
    /// `local`: the inference engines `yi local` serves, each its own plugin and provider.
    pub local: Option<LocalConfig>,
    /// `yi`: where Yi's own code is on this machine.
    pub yi: Option<YiConfig>,
}

/// `yi.source`: a checkout of Yi's code; set, a session is told where a fault in Yi is fixed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct YiConfig {
    pub source: Option<String>,
}

/// `local.autoStart` (on unless false) starts an engine when a session picks one of its models
/// and nothing answers; each engine keeps the model it last served and its own flags.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalConfig {
    pub auto_start: Option<bool>,
    pub splash: Option<LocalEngine>,
    pub llama_cpp: Option<LocalEngine>,
    pub mlx: Option<LocalEngine>,
}

/// One engine: `model` is `owner/repo[:variant]` or a local path, `port` its loopback port, and
/// `args` flags passed to the engine after Yi's own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalEngine {
    pub model: Option<String>,
    pub port: Option<u16>,
    pub args: Option<Vec<String>>,
}

/// Each local engine's plugin and provider name beside its key under `local` in config.json.
pub const LOCAL_ENGINES: [(&str, &str); 3] = [
    ("splash", "splash"),
    ("llama-cpp", "llamaCpp"),
    ("mlx", "mlx"),
];

/// The engine a settings row drives: `local.llamaCpp` is `llama-cpp`.
pub fn local_engine_of(setting: &str) -> Option<&'static str> {
    let key = setting.strip_prefix("local.")?;
    (LOCAL_ENGINES.iter())
        .find(|(_, each)| *each == key)
        .map(|(name, _)| *name)
}

impl LocalConfig {
    /// An engine's block by its plugin name, resolved through [`LOCAL_ENGINES`].
    pub fn engine(&self, name: &str) -> Option<&LocalEngine> {
        let (_, key) = LOCAL_ENGINES.iter().find(|(each, _)| *each == name)?;
        match *key {
            "splash" => self.splash.as_ref(),
            "llamaCpp" => self.llama_cpp.as_ref(),
            "mlx" => self.mlx.as_ref(),
            _ => None,
        }
    }
}

/// `rewrite`: the skill whose body guides the rewriter (unset, its own rules alone), the length
/// a session starts at (`medium`), and the rewriter's thinking level (`low`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RewriteConfig {
    pub skill: Option<String>,
    pub length: Option<RewriteLength>,
    pub thinking: Option<crate::model::Effort>,
}

/// `recap.auto`: recap finished work after a quiet spell and on return; unset is on, and
/// `/recap` works either way.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecapConfig {
    pub auto: Option<bool>,
}

/// `health.notice`: one line at the start of a session when an earlier one hit the same Yi failure
/// over and over; unset is on, and `yi stats --by failures` works either way.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HealthConfig {
    pub notice: Option<bool>,
}

/// How much a rewrite may add to the draft and how long it may run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RewriteLength {
    Short,
    #[default]
    Medium,
    Long,
}

/// Invariant: config and `yi login` accept the same ids; `/` splits `provider/id`.
pub fn is_provider_id(id: &str) -> bool {
    !id.is_empty() && !id.contains('/')
}

pub fn not_a_provider_id(id: &str) -> String {
    format!("`{id}` is not a provider id (empty, or holds `/`)")
}

/// Ids a custom provider may not take beside the catalog's: the classifier's bearer, the script.
const RESERVED_PROVIDERS: [&str; 2] = ["laya", "faux"];

/// A catalog provider's id or a reserved one: public names, never a user's value.
pub fn is_builtin_provider(id: &str) -> bool {
    crate::CATALOG_PROVIDERS
        .iter()
        .chain(&RESERVED_PROVIDERS)
        .any(|known| *known == id)
}

/// Invariant: no id is a built-in provider's, empty, or holds `/`, which splits `provider/id`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(try_from = "std::collections::BTreeMap<String, CustomProvider>")]
pub struct Providers(std::collections::BTreeMap<String, CustomProvider>);

impl Providers {
    pub fn get(&self, id: &str) -> Option<&CustomProvider> {
        self.0.get(id)
    }
}

impl TryFrom<std::collections::BTreeMap<String, CustomProvider>> for Providers {
    type Error = String;

    fn try_from(map: std::collections::BTreeMap<String, CustomProvider>) -> Result<Self, String> {
        if let Some(taken) = map.keys().find(|id| is_builtin_provider(id)) {
            return Err(format!(
                "providers: `{taken}` is a built-in provider id; name the custom one otherwise"
            ));
        }
        if let Some(bad) = map.keys().find(|id| !is_provider_id(id)) {
            return Err(format!("providers: {}", not_a_provider_id(bad)));
        }
        for (id, provider) in &map {
            let url = &provider.base_url;
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err(format!(
                    "providers.{id}.baseUrl: `{url}` is not an http(s) URL"
                ));
            }
            let mut seen = std::collections::BTreeSet::new();
            if let Some(bad) = (provider.models.iter())
                .find(|model| !seen.insert(&model.id) || model.id.is_empty())
            {
                return Err(format!(
                    "providers.{id}.models: `{}` is empty or declared twice",
                    bad.id
                ));
            }
        }
        Ok(Self(map))
    }
}

impl Providers {
    pub fn iter(&self) -> impl Iterator<Item = (&str, &CustomProvider)> {
        self.0.iter().map(|(id, provider)| (id.as_str(), provider))
    }
}

/// Speaks `api`, OpenAI chat completions when unset; the key is `apiKeyEnv`'s variable, else the
/// literal `apiKey`, sent as a bearer token on every wire, Anthropic messages included.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CustomProvider {
    pub base_url: String,
    pub api: Option<CustomApi>,
    pub api_key_env: Option<String>,
    pub api_key: Option<String>,
    #[serde(default)]
    pub models: Vec<CustomModel>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CustomModel {
    pub id: String,
    pub name: Option<String>,
    pub reasoning: Option<bool>,
    pub thinking_level_map: Option<serde_json::Value>,
    pub input: Option<Vec<CustomInput>>,
    pub context_window: Option<u64>,
    pub max_tokens: Option<u64>,
    pub cost: Option<CustomCost>,
    pub read_timeout_secs: Option<u64>,
}

/// The wire names [`crate::model::Model::api`] carries; config is strict, so any other refuses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub enum CustomApi {
    #[default]
    #[serde(rename = "openai-completions")]
    OpenAiCompletions,
    #[serde(rename = "openai-responses")]
    OpenAiResponses,
    #[serde(rename = "anthropic-messages")]
    AnthropicMessages,
}

impl CustomApi {
    pub const ALL: [Self; 3] = [
        Self::OpenAiCompletions,
        Self::OpenAiResponses,
        Self::AnthropicMessages,
    ];
    pub const fn wire(self) -> &'static str {
        match self {
            Self::OpenAiCompletions => "openai-completions",
            Self::OpenAiResponses => "openai-responses",
            Self::AnthropicMessages => "anthropic-messages",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CustomInput {
    Text,
    Image,
}

/// Dollars per million tokens; an unset rate is 0.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CustomCost {
    pub input: Option<serde_json::Number>,
    pub output: Option<serde_json::Number>,
    pub cache_read: Option<serde_json::Number>,
    pub cache_write: Option<serde_json::Number>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DiscoveredCustomModel {
    pub id: String,
    pub name: Option<String>,
    pub context_window: Option<u64>,
    /// Splash and vLLM name the served window `context_length` and `max_model_len`.
    #[serde(default, deserialize_with = "lenient_u64")]
    pub context_length: Option<u64>,
    #[serde(default, deserialize_with = "lenient_u64")]
    pub max_model_len: Option<u64>,
    pub max_tokens: Option<u64>,
    #[serde(default, deserialize_with = "lenient_reasoning")]
    pub reasoning: Option<bool>,
    #[serde(default, deserialize_with = "lenient_u64")]
    pub max_output_tokens: Option<u64>,
    #[serde(default, deserialize_with = "lenient_limit")]
    pub limit: Option<DiscoveredCustomLimit>,
    pub input: Option<Vec<CustomInput>>,
    pub capabilities: Option<DiscoveredCustomCapabilities>,
    pub variants: Option<serde_json::Value>,
}

/// A model list's `limit` object. A field it does not carry is absent; a shape that is not this
/// one costs the two limits downstream, never the model that carries it.
#[derive(Debug, Clone)]
pub struct DiscoveredCustomLimit {
    pub context: Option<u64>,
    pub output: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CustomModelList {
    pub data: Vec<DiscoveredCustomModel>,
}

fn lenient_u64<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(serde_json::Value::deserialize(deserializer)?.as_u64())
}

fn lenient_limit<'de, D>(deserializer: D) -> Result<Option<DiscoveredCustomLimit>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(DiscoveredCustomLimit::from_value(&value))
}

/// A model list's `reasoning.type`: `only` and `both` think, any other value or none does not.
pub fn reasoning_kind_thinks(kind: Option<&str>) -> bool {
    matches!(kind, Some("only" | "both"))
}

fn lenient_reasoning<'de, D>(deserializer: D) -> Result<Option<bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match &value {
        serde_json::Value::Bool(enabled) => Some(*enabled),
        serde_json::Value::Object(map) => {
            if reasoning_kind_thinks(map.get("type").and_then(serde_json::Value::as_str)) {
                Some(true)
            } else {
                map.get("enabled").and_then(serde_json::Value::as_bool)
            }
        }
        _ => None,
    })
}

impl DiscoveredCustomLimit {
    pub fn from_value(value: &serde_json::Value) -> Option<Self> {
        value.as_object()?;
        Some(Self {
            context: value.get("context").and_then(serde_json::Value::as_u64),
            output: value.get("output").and_then(serde_json::Value::as_u64),
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct DiscoveredCustomCapabilities {
    pub image_input: Option<bool>,
}

/// Invariant: a level the list's `variants` omits maps to null, so it is unsupported rather than
/// defaulted; `off` is left out because a variants table only names thinking levels.
fn discovered_level_map(variants: &serde_json::Value) -> Option<serde_json::Value> {
    let variants = variants.as_object().filter(|map| !map.is_empty())?;
    Some(crate::model::Effort::level_map(
        crate::model::Effort::ALL
            .into_iter()
            .filter(|effort| *effort != crate::model::Effort::Off)
            .map(|effort| {
                let sent = variants
                    .get(effort.as_str())
                    .and_then(|variant| variant.get("reasoningEffort"))
                    .and_then(serde_json::Value::as_str);
                (effort, sent)
            }),
    ))
}

/// The first limit a model list advertises positively; a zero is a sentinel, not a cap, so it
/// falls through to the next field rather than ending the chain.
fn advertised(values: impl IntoIterator<Item = Option<u64>>) -> Option<u64> {
    values.into_iter().flatten().find(|tokens| *tokens > 0)
}

impl CustomProvider {
    pub fn discovered_catalog(&self, id: &str, list: CustomModelList) -> Vec<crate::model::Model> {
        let mut provider = self.clone();
        provider.models = list
            .data
            .into_iter()
            .filter_map(|model| {
                let limit = model.limit.unwrap_or(DiscoveredCustomLimit {
                    context: None,
                    output: None,
                });
                let context_window = advertised([
                    model.context_window,
                    limit.context,
                    model.context_length,
                    model.max_model_len,
                ]);
                let max_tokens =
                    advertised([model.max_tokens, model.max_output_tokens, limit.output])
                        .or(context_window);
                if model.id.is_empty() {
                    return None;
                }
                let input = model.input.or_else(|| {
                    model.capabilities.and_then(|capabilities| {
                        (capabilities.image_input.unwrap_or(false))
                            .then_some(vec![CustomInput::Text, CustomInput::Image])
                    })
                });
                Some(CustomModel {
                    id: model.id,
                    name: model.name,
                    reasoning: model.reasoning,
                    thinking_level_map: model.variants.as_ref().and_then(discovered_level_map),
                    input,
                    cost: None,
                    context_window,
                    max_tokens,
                    read_timeout_secs: None,
                })
            })
            .collect();
        provider.catalog(id)
    }
}
impl CustomProvider {
    /// The catalog entries this provider declares under `id`.
    pub fn catalog(&self, id: &str) -> Vec<crate::model::Model> {
        let rate = |set: Option<&serde_json::Number>| set.cloned().unwrap_or_else(|| 0u64.into());
        let base_url = self.base_url.trim_end_matches('/').to_owned();
        let api = self.api.unwrap_or_default();
        let compat = match api {
            CustomApi::OpenAiCompletions => Some(serde_json::json!({"plainMaxTokens": true})),
            CustomApi::OpenAiResponses => None,
            CustomApi::AnthropicMessages => Some(serde_json::json!({"bearerAuth": true})),
        };
        (self.models.iter())
            .map(|model| {
                let cost = model.cost.clone().unwrap_or_default();
                let input = model.input.as_deref().unwrap_or(&[CustomInput::Text]);
                crate::model::Model {
                    id: model.id.clone(),
                    name: model.name.clone().unwrap_or_else(|| model.id.clone()),
                    api: api.wire().to_owned(),
                    provider: id.to_owned(),
                    base_url: base_url.clone(),
                    reasoning: model.reasoning.unwrap_or(false),
                    input: (input.iter())
                        .map(|kind| match kind {
                            CustomInput::Text => "text".to_owned(),
                            CustomInput::Image => "image".to_owned(),
                        })
                        .collect(),
                    cost: crate::model::ModelCost {
                        input: rate(cost.input.as_ref()),
                        output: rate(cost.output.as_ref()),
                        cache_read: rate(cost.cache_read.as_ref()),
                        cache_write: rate(cost.cache_write.as_ref()),
                        tiers: None,
                    },
                    context_window: model.context_window.unwrap_or(128_000),
                    max_tokens: model.max_tokens.unwrap_or(16_384),
                    compat: compat.clone(),
                    thinking_level_map: model.thinking_level_map.clone(),
                    headers: None,
                    read_timeout_secs: model.read_timeout_secs,
                }
            })
            .collect()
    }
}

/// `memory.importClaude`: off stops the start-of-session import and nothing else; the
/// `yi memory import-claude` verb still runs it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemoryConfig {
    pub import_claude: Option<bool>,
}

/// `webSearch.engine`: the OpenRouter server-search engine; unset is `exa`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebSearchConfig {
    pub engine: Option<String>,
}

/// `mail.hopLimit`: the longest chain of letters between sessions, each sent by a turn another
/// letter woke, before a send is refused; unset is 20.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MailConfig {
    pub hop_limit: Option<u32>,
}

/// `browser.path`: a program run instead of the engine's own; `browser.engine`: the page engine
/// and `browser.automation`: what drives pages for the model, each Moli unless set.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserConfig {
    pub path: Option<String>,
    pub engine: Option<BrowserEngine>,
    pub automation: Option<BrowserAutomation>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BrowserEngine {
    #[default]
    Moli,
    Chrome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BrowserAutomation {
    Moli,
    AgentBrowser,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpenApp {
    pub name: String,
    pub command: Vec<String>,
}

/// `permissions.mode`: the mode a run starts in when no `--auto`, `--confirm` or `--yolo` is
/// given; unset is `auto`. `yi setup` writes it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PermissionsConfig {
    pub mode: Option<ModeName>,
    /// Directories contained commands and write tools may write besides the workspace.
    pub allow_write: Option<Vec<String>>,
    /// Calls that run unasked, each `TOOL PATTERN`: `bash cargo test*`. A refusal names its rule.
    pub allow: Option<Vec<String>>,
}

/// `egress`: hosts a contained command reaches unasked, beside the seed list. Read from the home
/// config alone, so a tree cannot name its own exfiltration host.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SandboxConfig {
    pub egress: Option<Vec<crate::egress::Domain>>,
    pub host_recipes: Option<Vec<HostRecipe>>,
}

/// `call`: words a command starts with, run outside the sandbox unasked while every `pin` (a path
/// in the tree) matches the trunk on origin. Read from the home config alone.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostRecipe {
    pub call: String,
    pub pin: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModeName {
    Auto,
    Ask,
    Yolo,
}

/// `classifier`: the endpoint's URL, one decision's deadline, and the confidence it points at
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClassifierConfig {
    pub url: Option<String>,
    pub timeout_ms: Option<u64>,
    /// Before `approval` existed: `false` is `wait-for-user`, `true` is `instant`.
    pub approve: Option<bool>,
    /// When the classifier answers an auto-mode approval; unset is `instant`.
    pub approval: Option<ApprovalMode>,
    pub allow_at: Option<serde_json::Number>,
    pub allow_destructive_at: Option<serde_json::Number>,
    pub ask_at: Option<serde_json::Number>,
    /// The `after-delay` wait before the classifier answers an ask nobody has; 0 never hands it over.
    pub ask_timeout_secs: Option<u64>,
    /// The score at which outside text is marked as addressing the agent: 0.8 when unset.
    pub screen_at: Option<serde_json::Number>,
    /// The head of a longer outside text the screen reads: 96 000 chars when unset.
    pub screen_max_chars: Option<u64>,
}

/// `instant` asks the classifier before the person; `after-delay` once the person has not
/// answered for `askTimeoutSecs`; `wait-for-user` never.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalMode {
    Instant,
    AfterDelay,
    WaitForUser,
}

/// `node`: overrides `~/.yi/node.json` field by field; `slots` bounds the kernels this
/// machine holds live at once, unset meaning no bound, and `isolation` the placements a spawn may ask for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeConfig {
    pub slots: Option<std::num::NonZeroU8>,
    pub isolation: Option<Vec<String>>,
}

/// One entry of `hosts`: `ssh` is the destination `ssh` takes (`user@machine` or a name from
/// `~/.ssh/config`); a host needs the `boxlite` program on its PATH; `hostKey` and `remoteUser` are the machine `yi daemon send` placed a daemon on; `noiseKey` is the public key a `yi host pair` pinned.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostConfig {
    pub ssh: Option<String>,
    pub host_key: Option<String>,
    pub remote_user: Option<String>,
    pub noise_key: Option<crate::pairing::NoiseKey>,
}

/// `relay.url`: the `host:port` of the `yi relay` both a paired host and its laptop dial.
/// `relay.listen`: the `address:port` this machine's own server keeps a `yi relay` at.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RelayConfig {
    pub url: Option<String>,
    pub listen: Option<String>,
}

/// `spend.alertTokens`, `spend.alertUsd` (a session and its children) and `spend.dayAlertUsd`
/// (the local day, every session): a notice per multiple crossed; absent, no alert.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpendConfig {
    pub alert_tokens: Option<u64>,
    pub alert_usd: Option<serde_json::Number>,
    pub day_alert_usd: Option<serde_json::Number>,
}

/// `check.gate`: the project's own check command, what a tree check with no command runs.
/// `check.gateBudgetS`: seconds that command may run (absent, the 600 a tree check gets).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckConfig {
    pub gate: Option<String>,
    pub gate_budget_s: Option<u64>,
}

/// `compaction.at` and `.reserve`: where the ceiling sits and the window kept clear for the summary.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompactionConfig {
    pub at: Option<u64>,
    pub reserve: Option<u64>,
}

/// Keys an older Yi read that this one does not, each with why it went: D182 deleted the
/// artifact and closure stop gates that `gates` switched.
const REMOVED: &[(&str, &str)] = &[
    ("gates", "the artifact and closure stop gates are gone"),
    (
        "models.autoReview",
        "the model auto-reviewer was removed; an ask the classifier does not settle goes to you",
    ),
    (
        "classifier.threshold",
        "skill selection is local and uses no remote threshold",
    ),
];

/// A key [`migrate`] dropped before the strict parse, and why, so a config that loaded
/// yesterday still loads and the caller names each drop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfigMigration {
    key: &'static str,
    why: &'static str,
}

impl std::fmt::Display for ConfigMigration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { key, why } = self;
        write!(f, "the config's `{key}` key is ignored: {why}; delete it")
    }
}

/// Rewrites a raw config into the shape [`UserConfig`] parses; a current config comes back
/// unchanged with no migrations, so running it twice is running it once.
pub fn migrate(config: &mut serde_json::Value) -> Vec<ConfigMigration> {
    fn remove(config: &mut serde_json::Value, path: &str) -> bool {
        match path.split_once('.') {
            Some((head, rest)) => config
                .get_mut(head)
                .is_some_and(|inner| remove(inner, rest)),
            None => config
                .as_object_mut()
                .is_some_and(|keys| keys.remove(path).is_some()),
        }
    }
    REMOVED
        .iter()
        .filter(|(key, _)| remove(config, key))
        .map(|&(key, why)| ConfigMigration { key, why })
        .collect()
}

/// The one config load, with the migrations it took. A current config skips `Value`, which
/// reads a doubled key last-wins and drops the error's line and column.
pub fn parse(raw: &str) -> Result<(UserConfig, Vec<ConfigMigration>), serde_json::Error> {
    let strict = match serde_json::from_str(raw) {
        Ok(config) => return Ok((config, Vec::new())),
        Err(error) => error,
    };
    let mut config = serde_json::from_str(raw)?;
    let applied = migrate(&mut config);
    if applied.is_empty() {
        return Err(strict);
    }
    Ok((serde_json::from_value(config)?, applied))
}

/// The nesting depth a family gets with no `rlm.maxDepth` set (D165's floor of the 1..=3 range).
pub const DEFAULT_MAX_DEPTH: u8 = 1;

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RlmConfig {
    pub max_depth: Option<u8>,
}

impl RlmConfig {
    /// The nesting depth a family may reach: the configured value clamped to 1..=3.
    pub fn depth(&self) -> u8 {
        self.max_depth.unwrap_or(DEFAULT_MAX_DEPTH).clamp(1, 3)
    }
}

/// `tui.follow`: `slide` keeps one-row following, `page` jumps half a pane, and `still`
/// holds the view while text arrives. Unset resolves to `page` unless macOS asks for `still`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FollowMode {
    Slide,
    #[default]
    Page,
    Still,
}

/// `tui.pace`: the streamed reveal's speed as a percentage of the default (100); `0` paints
/// text the instant it arrives, as before the reveal existed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TuiConfig {
    pub pace: Option<u16>,
    pub follow: Option<FollowMode>,
    pub typos: Option<bool>,
    pub complete: Option<CompleteEngine>,
    pub autocorrect: Option<bool>,
    pub subagent_linger_s: Option<u64>,
}

/// `tui.complete`: which word source fills the ghost suffix; `auto` blends both.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CompleteEngine {
    Off,
    #[default]
    Auto,
    Ngram,
    Apple,
}

/// `theme.dark` / `theme.light`: a shipped theme or `~/.yi/themes/<name>.json` for that ground;
/// unset, the built-in palette.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThemeConfig {
    pub dark: Option<String>,
    pub light: Option<String>,
    /// `theme.toolColor`: the older switch for the result, read where `resultColor` is unset; on colours the call too, off leaves it its own colour.
    pub tool_color: Option<bool>,
    /// `theme.callColor`: colour the code a tool call ran; false draws it in one tone.
    pub call_color: Option<bool>,
    /// `theme.resultColor`: colour a tool call's result; off unless true, so a result is one grey tone.
    pub result_color: Option<bool>,
}

/// `telemetry.enabled`: write one span per request, tool call, turn and compaction to
/// `<session file>.telemetry.jsonl`; off by default, on for every CI run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TelemetryConfig {
    pub enabled: Option<bool>,
}

/// `skills.global`: the skills under the home roots (`~/.yi`, `~/.agents`, `~/.pi`, `~/.claude`)
/// that the root session's catalog lists; absent, it lists only the repository's own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillRouting {
    #[default]
    Pointers,
    Preview,
    Auto,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkillsConfig {
    pub global: Option<Vec<String>>,
    pub routing: Option<SkillRouting>,
}

/// `catalog.refreshHours`: how old `~/.yi/catalog/<provider>.json` may be before a session
/// refreshes it in the background (24); `catalog.enabled: false` never fetches.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CatalogConfig {
    pub enabled: Option<bool>,
    pub refresh_hours: Option<u64>,
}

/// `console.titleIntro`: draw the title field at console start (on); `console.titleWeights`: scene
/// name to weight; `console.sidebar`: the state the console starts in, which ⌥b writes as it cycles.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConsoleConfig {
    pub auto_side: Option<bool>,
    pub auto_watch: Option<bool>,
    pub sound: Option<bool>,
    pub title_intro: Option<bool>,
    pub title_weights: Option<std::collections::BTreeMap<String, u32>>,
    pub sidebar: Option<SidebarState>,
    /// Project directories in the order the sidebar lists them; one with no sessions is ignored.
    pub project_order: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SidebarState {
    Rail,
    Full,
    Hidden,
}

/// `kernel.prewarm`: boot the IPython kernel in the background at session open so the first
/// cell pays execution only. Default on; `false` keeps the boot lazy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KernelConfig {
    pub prewarm: Option<bool>,
}

/// `edit.freeformGrammar`: send the patch language as a provider grammar
/// rather than a JSON argument. Off until a live round trip confirms it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EditConfig {
    pub freeform_grammar: Option<bool>,
}

/// `bash.autoBackgroundMs`: unset is 60 s, or off for a run that exits once idle; `0` is off.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BashConfig {
    pub auto_background_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanConfig {
    pub stale_reminder_turns: Option<u64>,
}

/// `plans.dir`, default `.yi/plans` relative to the workspace root. §17.1's project layer is
/// unbuilt, so it reads from the user's own config and is global to every workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlansConfig {
    pub dir: Option<String>,
}

/// D36: MCP is compiled in but runtime-gated; `mcp.enabled` is the switch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpConfig {
    pub enabled: Option<bool>,
    pub token_store: Option<String>,
}
