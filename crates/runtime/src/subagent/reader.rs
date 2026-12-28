use std::path::Path;
use std::sync::Arc;

use serde_json::{Map, Value};
use yi_types::message::AgentMessage;
use yi_types::url::{Scheme, Url};

use crate::session::{AgentSession, SessionConfig};

pub(crate) static READER: std::sync::LazyLock<String> = crate::packed::packed!("reader");
pub(crate) static READER_FENCED: std::sync::LazyLock<String> =
    crate::packed::packed!("reader_fenced");
pub(crate) static READER_UNFENCED: std::sync::LazyLock<String> =
    crate::packed::packed!("reader_unfenced");
pub(crate) static WORKER: std::sync::LazyLock<String> = crate::packed::packed!("worker");
pub(crate) static SUPERVISOR: std::sync::LazyLock<String> = crate::packed::packed!("supervisor");

fn reader_prompt(fenced: bool) -> String {
    let tail = if fenced {
        READER_FENCED.as_str()
    } else {
        READER_UNFENCED.as_str()
    };
    format!("{}{tail}", READER.as_str())
}

fn spoken_as(reader: &Reader) -> String {
    (reader.voice.clone()).unwrap_or_else(|| reader_prompt(reader.fenced))
}

pub(crate) const PARTITION_CAP: usize = 65_536;

pub(crate) fn full_child(refusal: &str) -> String {
    format!("{refusal}; role=\"root\" spawns a full child")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Reader,
    Worker,
    /// Reads, plans and delegates: its rows' children do every edit.
    Supervisor,
}

impl Role {
    const fn name(self) -> &'static str {
        match self {
            Self::Reader => "reader",
            Self::Worker => "worker",
            Self::Supervisor => "supervisor",
        }
    }

    pub(crate) const fn allowed_tools(self) -> &'static [&'static str] {
        match self {
            Self::Reader => &["read", "grep"],
            Self::Worker => &[
                "read",
                "grep",
                "edit",
                "write",
                "bash",
                "get_context",
                "ipython",
            ],
            Self::Supervisor => &["read", "grep", "get_context", "plan"],
        }
    }

    const fn default_tools(self) -> &'static [&'static str] {
        match self {
            Self::Reader | Self::Supervisor => self.allowed_tools(),
            Self::Worker => &["read", "grep", "edit", "write", "get_context"],
        }
    }

    const fn default_turns(self) -> u32 {
        match self {
            Self::Reader => 3,
            Self::Worker => 12,
            Self::Supervisor => 20,
        }
    }

    const fn max_turns(self) -> u32 {
        match self {
            Self::Reader => 10,
            Self::Worker | Self::Supervisor => 40,
        }
    }
}

/// The depth cap of a supervisor's own host: one level under it where `rlm.maxDepth` grants none.
pub(crate) fn supervised_cap(max_depth: u8) -> u8 {
    max_depth.max(2)
}

/// What a role refuses at spawn; a supervisor that could spawn nothing is refused here.
pub(crate) fn admits(
    role: Option<Role>,
    (forked, isolated): (bool, bool),
    depth: u8,
    max_depth: u8,
) -> Result<(), String> {
    let (seat, cap) = (depth.saturating_add(1), supervised_cap(max_depth));
    match role {
        Some(Role::Reader | Role::Supervisor) if forked || isolated => Err(full_child(&format!(
            "a {} gets a partition, not a fork, and writes nothing to isolate",
            role.map_or("reader", Role::name)
        ))),
        Some(Role::Worker) if forked => Err(full_child("a worker gets a partition, not a fork")),
        // A host at its own cap refuses every spawn in its own words; this arm is the seat's.
        Some(Role::Supervisor) if depth < max_depth && seat >= cap => Err(format!(
            "a supervisor here would sit at depth {seat} of {cap} and could spawn nothing; give its rows to readers and workers yourself"
        )),
        _ => Ok(()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reader {
    pub role: Role,
    pub tools: Vec<String>,
    pub turns: u32,
    pub schema: Option<Value>,
    pub shared_through: Option<usize>,
    pub fenced: bool,
    /// The host's own prompt for this child, in place of the reader's.
    pub voice: Option<String>,
}

/// What the host itself hands a reader it spawns, which no caller's kwargs can name.
pub(crate) struct Given {
    pub(crate) seed: String,
    pub(crate) voice: String,
    pub(crate) model: Option<yi_types::model::Model>,
}

pub(crate) fn parse(kwargs: &Map<String, Value>) -> Result<Option<Reader>, String> {
    let role = match super::optional_string(kwargs, "role")?.as_deref() {
        None | Some("root") => {
            if let Some(key) = (["tools", "turns"].iter()).find(|key| kwargs.contains_key(**key)) {
                return Err(format!(
                    "rlm.run {key} shapes a reader or a worker; add role=\"reader\" or role=\"worker\""
                ));
            }
            // Refused before the work: a full child's answer is judged only once all of it is done.
            if let Some(schema) = schema_of(kwargs)? {
                if kwargs.get("check").is_some_and(|check| !check.is_null()) {
                    return Err("a child with a check owes {\"value\": …, \"discoveries\": […]}; drop schema or check".to_owned());
                }
                crate::schema::Schema::from_value(schema)
                    .map_err(|error| format!("rlm.run schema: {error}"))?;
            }
            return Ok(None);
        }
        Some("reader") => Role::Reader,
        Some("worker") => Role::Worker,
        Some("supervisor") if kwargs.contains_key("tools") => {
            return Err(
                "a supervisor's tools are read, grep, get_context and plan; drop tools".to_owned(),
            );
        }
        Some("supervisor") => Role::Supervisor,
        Some(other) => {
            return Err(format!(
                "rlm.run role must be \"reader\", \"worker\", \"supervisor\" or \"root\", got {other}"
            ));
        }
    };
    if kwargs.get("check").is_some_and(|check| !check.is_null()) {
        return Err(match role {
            Role::Supervisor => "a supervisor runs no check itself; put it on a row".to_owned(),
            _ => full_child(&format!("a {} answers once and runs no check", role.name())),
        });
    }
    Ok(Some(Reader {
        role,
        tools: tools_of(kwargs, role)?,
        turns: turns_of(kwargs, role)?,
        schema: schema_of(kwargs)?,
        shared_through: None,
        fenced: false,
        voice: None,
    }))
}

fn tools_of(kwargs: &Map<String, Value>, role: Role) -> Result<Vec<String>, String> {
    let allowed = role.allowed_tools();
    let Some(value) = kwargs.get("tools").filter(|value| !value.is_null()) else {
        return Ok(role
            .default_tools()
            .iter()
            .map(|name| (*name).to_owned())
            .collect());
    };
    let names = value
        .as_array()
        .ok_or("rlm.run tools must be a list of tool names")?
        .iter()
        .map(|name| name.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()
        .ok_or("rlm.run tools must be a list of tool names")?;
    match names.iter().find(|name| !allowed.contains(&name.as_str())) {
        Some(name) => Err(full_child(&format!(
            "a {} may call {}, not {name}",
            role.name(),
            spoken(allowed)
        ))),
        None => Ok(names),
    }
}

fn spoken(names: &[&str]) -> String {
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => names.join(", "),
    }
}

fn schema_of(kwargs: &Map<String, Value>) -> Result<Option<Value>, String> {
    match kwargs.get("schema") {
        None | Some(Value::Null) => Ok(None),
        Some(schema @ Value::Object(_)) => Ok(Some(schema.clone())),
        Some(other) => Err(format!(
            "rlm.run schema must be a JSON schema object, got {other}"
        )),
    }
}

/// A full child's answer shape, which its last reply is checked against and repaired from once.
/// Any other role got its own from the factory, with the prefix it shares.
pub(super) fn shape_root(child: &AgentSession, kwargs: &Map<String, Value>) {
    if !matches!(parse(kwargs), Ok(None)) {
        return;
    }
    let shape = crate::session::RequestShape {
        schema: schema_of(kwargs).ok().flatten(),
        shared_through: None,
    };
    if shape.schema.is_some() {
        child.set_request_shape(shape);
    }
}

fn turns_of(kwargs: &Map<String, Value>, role: Role) -> Result<u32, String> {
    let most = role.max_turns();
    match kwargs.get("turns") {
        None | Some(Value::Null) => Ok(role.default_turns()),
        Some(value) => value
            .as_u64()
            .and_then(|turns| u32::try_from(turns).ok())
            .filter(|turns| (1..=most).contains(turns))
            .ok_or_else(|| format!("rlm.run turns must be 1 to {most}, got {value}")),
    }
}

pub fn session(
    provider: Arc<crate::provider::ProviderStream>,
    build: crate::subagent::ChildBuild<'_>,
    reader: &Reader,
    (tools, kernel): (
        impl FnOnce() -> Vec<Arc<dyn yi_tools::Tool>>,
        impl FnOnce(&AgentSession) -> Option<Arc<dyn yi_tools::Tool>>,
    ),
    (cwd, home): (std::path::PathBuf, &Path),
    broker: Option<Arc<crate::permission::PermissionBroker>>,
    rules: Option<Arc<crate::rules::RuleEngine>>,
) -> AgentSession {
    // A pointer the child has no `read` to follow would be a lie about its tools.
    let admitted = |name: &str| reader.turns > 1 && reader.tools.iter().any(|tool| tool == name);
    let reads = admitted("read");
    let pointer = || crate::skills::child_pointer(&build.link);
    let mut child = AgentSession::new(
        SessionConfig {
            system_prompt: match reader.role {
                Role::Reader if reads => format!("{}\n\n{}", spoken_as(reader), pointer()),
                Role::Reader => spoken_as(reader),
                Role::Worker | Role::Supervisor => String::new(),
            },
            model: build.model,
            thinking_level: build.thinking,
            tool_execution: yi_loop::ExecutionMode::default(),
        },
        provider,
    );
    if reader.role == Role::Worker {
        let pointer = reads.then(pointer);
        child.install_extensions(crate::ext::narrow(&cwd, home, WORKER.as_str(), pointer));
        child.enable_compaction();
    }
    child.set_turn_cap(reader.turns);
    child.set_request_shape(crate::session::RequestShape {
        schema: reader.schema.clone(),
        shared_through: reader.shared_through,
    });
    let wall = build.wall.clone();
    child.set_wall(build.wall);
    if let Some(rules) = rules {
        if reader.role == Role::Worker {
            crate::rules::attach_rules(&child, Arc::clone(&rules));
            let rearm = Arc::clone(&rules);
            child.set_on_compacted(Arc::new(move || rearm.rearm()));
        }
        child.set_rules_engine(rules);
    }
    let mut named: Vec<_> = tools()
        .into_iter()
        .filter(|tool| admitted(tool.name()))
        .collect();
    if admitted("ipython") {
        named.extend(kernel(&child));
    }
    let resolver = crate::fetch::Resolver::for_child(
        cwd.clone(),
        wall,
        build.link.child_name.clone(),
        child.store_handle(),
        broker.as_deref(),
    )
    .with_home(home.to_path_buf())
    .with_job_owner(child.job_owner());
    let resolver = match build.link.host.upgrade() {
        Some(host) => {
            child.set_spills(crate::wiring::board_spills(&host.board()));
            resolver
                .with_transcripts(Arc::new(crate::fetch::ParentTranscript(
                    build.link.host.clone(),
                )))
                .with_member_trees(Arc::new(crate::fetch::ParentTrees(build.link.host.clone())))
                .with_plans_dir(host.options.plans_dir.clone())
        }
        None => resolver,
    };
    crate::fetch::route_urls(&mut named, &Arc::new(resolver));
    if named.iter().any(|tool| tool.name() == "bash") {
        crate::wiring::wire_job_completions(&child);
    }
    if named.is_empty() {
        child.set_reuse(yi_types::model::Reuse::OneShot);
    }
    child.use_tools(named, cwd, broker);
    child
}

pub(crate) fn partition(
    resolver: &crate::fetch::Resolver,
    entries: &[String],
    wall: &crate::wall::Wall,
    cwd: &Path,
    reader: bool,
) -> Result<String, String> {
    let mut out = String::new();
    for (index, raw) in entries.iter().enumerate() {
        let url: Url = raw
            .parse()
            .map_err(|error| format!("partition {raw}: {error}"))?;
        if let Some(reason) = match url.scheme().as_str() {
            "kernel" => Some("a kernel value rides context_keys, not the partition"),
            "family" if reader => Some(
                "a family entry shows a reader only its sidecar; a computed value rides context_keys",
            ),
            _ => None,
        } {
            return Err(format!("partition {raw}: {reason}"));
        }
        if let Some(denied) = wall.check_url(&url, cwd) {
            return Err(format!(
                "the partition names what its wall denies. {denied}"
            ));
        }
        let mut room = PARTITION_CAP.saturating_sub(out.len());
        if room == 0 {
            out.push_str(&format!(
                "[… kept {index} of {} partition entries: partition cap {PARTITION_CAP} bytes; \
                 entries {} to {} (from {raw}) go in another reader's partition]\n",
                entries.len(),
                index.saturating_add(1),
                entries.len()
            ));
            break;
        }
        let fetched = resolver
            .fetch(&url)
            .map_err(|error| format!("partition {raw}: {error}"))?;
        let first = url
            .fragment()
            .map_or(1, |range| usize::try_from(range.start().get()).unwrap_or(1));
        let mut kept = Vec::new();
        let lines: Vec<&str> = fetched.text.lines().collect();
        for (line, number) in lines.iter().zip(first..) {
            let numbered = format!("{number}:{line}");
            let Some(left) = room.checked_sub(numbered.len().saturating_add(1)) else {
                room = 0;
                break;
            };
            room = left;
            kept.push(numbered);
        }
        let text = crate::ext::sanitize(&kept.join("\n")).into_owned();
        out.push_str(&crate::ext::fence(raw, "untrusted", &text, None));
        out.push_str("\n\n");
        if kept.len() < lines.len() {
            let (next, last) = (
                first.saturating_add(kept.len()),
                first.saturating_add(lines.len()).saturating_sub(1),
            );
            let rest = match url.scheme() {
                Scheme::Local => format!("read path={} offset={next}", url.path()),
                _ => "not inlined".to_owned(),
            };
            out.push_str(&format!(
                "[… kept {} of {} lines of {raw}: partition cap {PARTITION_CAP} bytes; \
                 lines {next}-{last}: {rest}]\n\n",
                kept.len(),
                lines.len()
            ));
        }
    }
    Ok(out)
}

fn entries(kwargs: &Map<String, Value>) -> Result<Vec<String>, String> {
    match kwargs.get("partition") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| "rlm.run partition must be a list of URLs".to_owned()),
        Some(_) => Err("rlm.run partition must be a list of URLs".to_owned()),
    }
}

pub(crate) fn walls_writes(kwargs: &mut Map<String, Value>) {
    let denied = kwargs
        .entry("deny_write")
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Value::Array(paths) = denied
        && !paths.iter().any(|path| path == ".")
    {
        paths.push(Value::from("."));
    }
}

pub(crate) fn brief(
    host: &super::SubagentHost,
    kwargs: &Map<String, Value>,
    prompt: String,
    cast: &mut super::build::Cast,
) -> Result<(Option<String>, String), String> {
    let named = entries(kwargs)?;
    let fenced = match (named.is_empty(), host.resolver.get()) {
        (true, _) => None,
        (false, Some(resolver)) => Some(partition(
            resolver,
            &named,
            &cast.2,
            &host.options.cwd,
            cast.3.is_some(),
        )?),
        (false, None) => return Err("this session resolves no partition".to_owned()),
    };
    let question = match schema_of(kwargs)? {
        Some(schema) if cast.3.is_none() => format!(
            "{prompt}\n\nWhen the work is done, end with one JSON object matching this schema, and nothing else in that message:\n{schema}"
        ),
        Some(schema) => {
            format!("{prompt}\n\nReply with one JSON object matching this schema:\n{schema}")
        }
        None => prompt,
    };
    let Some(reader) = cast.3.as_mut() else {
        return Ok((None, format!("{}{question}", fenced.unwrap_or_default())));
    };
    reader.fenced = fenced.is_some();
    Ok((fenced, question))
}

/// A reader marks its partition when a sibling sent it lately or a fan-out shares it (D314).
pub(crate) fn share(
    host: &super::SubagentHost,
    kwargs: &Map<String, Value>,
    seed: Option<&String>,
    cast: &mut super::build::Cast,
) -> Option<Stagger> {
    let (Some(reader), Some(text)) = (cast.3.as_mut(), seed) else {
        return None;
    };
    let seen = seen_recently(host, text);
    let gathered = kwargs.get("readers").and_then(Value::as_u64).unwrap_or(1) > 1;
    reader.shared_through = (seen || gathered).then_some(0);
    reader.shared_through?;
    let shape = format!(
        "{}{:?}{:?}{:?}{text}",
        cast.0.id, reader.role, reader.tools, reader.schema
    );
    Some(stagger(host, crate::fetch::content_hash(&shape)))
}

const STAGGER_BOUND: std::time::Duration = std::time::Duration::from_secs(20);

/// An entry is read once the response writing it begins: a follower waits for its lead (§9.4).
pub(crate) enum Stagger {
    Lead(tokio::sync::watch::Sender<bool>),
    Follow(tokio::sync::watch::Receiver<bool>),
}

fn stagger(host: &super::SubagentHost, key: String) -> Stagger {
    let Ok(mut leads) = host.leads.lock() else {
        return Stagger::Lead(tokio::sync::watch::channel(false).0);
    };
    leads.retain(|_, lead| !*lead.borrow() && lead.has_changed().is_ok());
    if let Some(lead) = leads.get(&key) {
        return Stagger::Follow(lead.clone());
    }
    let (sender, lead) = tokio::sync::watch::channel(false);
    leads.insert(key, lead);
    Stagger::Lead(sender)
}

impl Stagger {
    pub(crate) fn arm(self, child: &AgentSession) -> Option<tokio::sync::watch::Receiver<bool>> {
        let sender = match self {
            Self::Follow(lead) => return Some(lead),
            Self::Lead(sender) => sender,
        };
        let mut events = child.subscribe();
        drop(tokio::spawn(async move {
            let began = async {
                while let Ok(event) = events.recv().await {
                    if response_began(&event) {
                        break;
                    }
                }
            };
            let _bounded = tokio::time::timeout(STAGGER_BOUND, began).await;
            let _followers_may_be_gone = sender.send(true);
        }));
        None
    }
}

pub(crate) async fn follow(lead: Option<tokio::sync::watch::Receiver<bool>>) {
    if let Some(mut lead) = lead {
        let _begun_or_bounded =
            tokio::time::timeout(STAGGER_BOUND, lead.wait_for(|begun| *begun)).await;
    }
}

fn response_began(event: &yi_types::event::AgentEvent) -> bool {
    use yi_types::event::AgentEvent;
    match event {
        // The loop sends a request's start and waits as other events: an update is upstream bytes.
        AgentEvent::MessageUpdate { .. } | AgentEvent::AgentEnd { .. } => true,
        AgentEvent::MessageEnd { message } => {
            matches!(message, yi_types::message::AgentMessage::Assistant { .. })
        }
        _ => false,
    }
}

const SHARED_WINDOW: std::time::Duration = std::time::Duration::from_secs(300);

fn seen_recently(host: &super::SubagentHost, text: &str) -> bool {
    let Ok(mut seen) = host.partitions.lock() else {
        return false;
    };
    let now = std::time::Instant::now();
    seen.retain(|_, at| now.duration_since(*at) < SHARED_WINDOW);
    seen.insert(crate::fetch::content_hash(text), now).is_some()
}

/// Cut where compaction cuts. Invariant: a seed fills at most this share of the child's window and
/// never passes its compaction threshold, so the first request has room for the brief and its turn.
const FORK_CEILING_PERCENT: u64 = 80;

pub(super) fn seed_for_fork(
    parent: &dyn Fn() -> Vec<AgentMessage>,
    fork: super::Fork,
    model: &yi_types::model::Model,
) -> Vec<AgentMessage> {
    let wanted = match fork {
        super::Fork::None => return Vec::new(),
        super::Fork::All => None,
        super::Fork::LastN(turns) => Some(usize::try_from(turns).unwrap_or(usize::MAX)),
    };
    let parent = parent();
    let start = wanted.map_or(0, |wanted| {
        let typed: Vec<usize> = parent
            .iter()
            .enumerate()
            .filter(|(_, message)| match message {
                AgentMessage::User {
                    attribution,
                    timestamp,
                    ..
                } => attribution.reads_as_typed(*timestamp),
                _ => false,
            })
            .map(|(index, _)| index)
            .collect();
        typed
            .len()
            .checked_sub(wanted)
            .and_then(|index| typed.get(index).copied())
            .unwrap_or(0)
    });
    let tail = parent.get(start..).unwrap_or_default();
    let window = model.usable_context_window();
    let reserve = yi_context::Settings::default().reserve_for(model).0;
    let share = window.saturating_mul(FORK_CEILING_PERCENT) / 100;
    let below = window.saturating_sub(reserve);
    let (budget, rule) = if share <= below {
        (
            share,
            format!("{FORK_CEILING_PERCENT}% of the child's {window}-token window"),
        )
    } else {
        (
            below,
            format!("the child's {window}-token window less the compaction reserve"),
        )
    };
    let first = crate::compaction::fitting_start(tail, yi_context::Tokens(budget));
    let kept = tail.get(first.unwrap_or(tail.len())..).unwrap_or_default();
    if kept.len() == tail.len() {
        return kept.to_vec();
    }
    // The notice also keeps a cut seed from opening on an assistant turn.
    let notice = format!(
        "[… fork kept {} of {} messages: {rule} is {budget} tokens; history://parent/since/0 has the rest]",
        kept.len(),
        tail.len()
    );
    let notice = crate::session::host_text(yi_types::message::HostSource::Notice, &notice);
    std::iter::once(notice)
        .chain(kept.iter().cloned())
        .collect()
}

/// Invariant: store before memory, so a respawn that reloads the store still opens on it.
pub(crate) fn seed(child: &AgentSession, mut seed: Vec<AgentMessage>, partition: Option<String>) {
    seed.extend(partition.map(|text| crate::session::task(&text)));
    if seed.is_empty() {
        return;
    }
    if let Some(store) = child.store() {
        let mut store = yi_session::lock_session(&store);
        for message in &seed {
            let _kept_in_memory_either_way = store.append_message("main", message.clone());
        }
    }
    child.seed_messages(seed);
}

#[cfg(test)]
mod tests {
    use super::seed_for_fork;
    use crate::subagent::Fork;
    use yi_types::message::{AgentMessage, UserContent};

    /// Dies with the depth arm of [`super::admits`]: a supervisor that could spawn nothing would
    /// be admitted, read its area and then be refused its first row.
    #[test]
    fn a_supervisor_is_refused_where_it_could_spawn_nothing() {
        use super::{Role, admits};
        let seat =
            |depth, max_depth| admits(Some(Role::Supervisor), (false, false), depth, max_depth);
        assert_eq!(
            seat(0, 1),
            Ok(()),
            "under a root it gets a level the config did not grant"
        );
        assert_eq!(
            seat(1, 3),
            Ok(()),
            "the config's third level seats a second one"
        );
        assert_eq!(
            seat(1, 1),
            Ok(()),
            "a host at its cap refuses in its own words"
        );
        for (depth, max_depth, said) in [(1, 2, "depth 2 of 2"), (2, 3, "depth 3 of 3")] {
            let refused = seat(depth, max_depth).err().unwrap_or_default();
            assert!(
                refused.contains(said) && refused.contains("could spawn nothing"),
                "{depth}/{max_depth}: {refused}"
            );
        }
        for shape in [(true, false), (false, true)] {
            let refused = admits(Some(Role::Supervisor), shape, 0, 1)
                .err()
                .unwrap_or_default();
            assert!(
                refused.contains("a supervisor gets a partition, not a fork"),
                "{refused}"
            );
        }
        assert_eq!(
            admits(Some(Role::Reader), (false, false), 1, 1),
            Ok(()),
            "depth is the host's to refuse"
        );
    }

    #[test]
    fn a_small_window_seed_stops_at_the_compaction_threshold() {
        let parent = || {
            vec![
                AgentMessage::user_input(UserContent::Text("old".to_owned()), 0),
                AgentMessage::user_input(UserContent::Text("x".repeat(80_000)), 0),
                AgentMessage::user_input(UserContent::Text("now".to_owned()), 0),
            ]
        };
        let model = yi_types::model::Model {
            max_tokens: 0,
            context_window: 32_768,
            ..yi_ai::faux::faux_model()
        };
        let seed = seed_for_fork(&parent, Fork::All, &model);
        let notice = seed.first().map(|m| format!("{m:?}")).unwrap_or_default();
        assert_eq!(seed.len(), 2, "only the last turn fits: {seed:?}");
        assert!(
            notice.contains("less the compaction reserve is 16384 tokens"),
            "{notice}"
        );
    }
}
