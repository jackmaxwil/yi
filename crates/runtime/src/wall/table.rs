use serde_json::{Map, Value};

use super::Wall;

/// How one effect meets one deny kind of a holder's wall; the four words are closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Meet {
    /// Its named targets are judged against the wall before it runs, by the seam or its handler.
    Checked,
    /// Under the sandbox profile, which carries the wall, where one exists outside yolo; else only
    /// a text check a `$(…)` passes. Confining a launch wall in every mode is #2549's rule.
    Confined,
    /// Refused whenever the holder's wall has an entry of this kind; the text is what it reaches.
    Refused(&'static str),
    /// It cannot touch this kind on the model's behalf; the text is the reason a reviewer judges.
    Inert(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub name: &'static str,
    pub read: Meet,
    pub write: Meet,
    pub url: Meet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Fork,
    Container,
    LaneRemote,
    McpServer,
    Browser,
    Checkpoint,
    Egress,
    /// A launcher's check command: `yi ask --check`, a prompt's `_meta.yi.check`.
    Check,
}

impl Effect {
    pub const ALL: [Self; 8] = [
        Self::Fork,
        Self::Container,
        Self::LaneRemote,
        Self::McpServer,
        Self::Browser,
        Self::Checkpoint,
        Self::Egress,
        Self::Check,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Fork => "effect:fork",
            Self::Container => "effect:container",
            Self::LaneRemote => "effect:lane.remote",
            Self::McpServer => "effect:mcp.server",
            Self::Browser => "effect:browser",
            Self::Checkpoint => "effect:checkpoint",
            Self::Egress => "effect:egress",
            Self::Check => "effect:check",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Table(pub &'static [Row]);

impl Default for Table {
    fn default() -> Self {
        Self(ROWS)
    }
}

/// The lift for a call a launch-walled holder made.
pub const LAUNCHED: &str = "This session's wall was set when it was launched, and it holds for the whole run: report what you needed instead.";

/// The lift for a child refused at its spawn, which its spawner reads.
pub const SPAWNED: &str = "A child's wall is its role's and its deny words plus every wall above this session, and a checkout or container of its own would carry none of it.";

/// Invariant: a search provider reaches only the public web, so only a web `deny_url` entry is
/// an entry of the url kind for `web_search`; a Yi address such as `history://` is not one.
fn kinds(wall: &Wall, name: &str) -> [(&'static str, bool); 3] {
    let web = |url: &&String| url.starts_with("http://") || url.starts_with("https://");
    let url = match name {
        "web_search" => wall.deny_url.iter().any(|url| web(&url)),
        _ => !wall.deny_url.is_empty(),
    };
    [
        ("deny_read", !wall.deny_read.is_empty()),
        ("deny_write", !wall.deny_write.is_empty()),
        ("deny_url", url),
    ]
}

impl Table {
    /// Invariant: only a launch wall with an entry is asked anything, so an unwalled holder and
    /// one a model walled take the path they took before the table; a name with no row refuses.
    pub fn gate(&self, name: &str, shown: &str, wall: &Wall, lift: &str) -> Option<String> {
        if !wall.binding() || wall.is_empty() {
            return None;
        }
        if let Some(why) = wall.unlisted() {
            let reach = format!(
                "any working copy of this repository, since git's list of them could not be read ({why}) and no call is judged against part of it"
            );
            let kinds = kinds(wall, name).into_iter().filter(|(_, has)| *has);
            return Some(refusal(
                shown,
                &reach,
                &kinds.map(|(kind, _)| kind).collect::<Vec<_>>(),
                lift,
            ));
        }
        if let Some(entry) = wall.unjudged() {
            let why = "no check ever asked git's store about it";
            let reach = format!(
                "whatever a read entry added after launch walls, {}, since {why}",
                entry.display()
            );
            return Some(refusal(shown, &reach, &["deny_read"], lift));
        }
        let Some(row) = self.0.iter().find(|row| row.name == name) else {
            let kinds = kinds(wall, name).into_iter().filter(|(_, has)| *has);
            let kinds: Vec<&str> = kinds.map(|(kind, _)| kind).collect();
            let reach = "anything, since it has no row in the wall table";
            return Some(refusal(shown, reach, &kinds, lift));
        };
        let mut reach = None;
        let mut named = Vec::new();
        for (meet, (kind, has)) in [row.read, row.write, row.url]
            .into_iter()
            .zip(kinds(wall, name))
        {
            if let (Meet::Refused(what), true) = (meet, has) {
                reach.get_or_insert(what);
                named.push(kind);
            }
        }
        reach.map(|reach| refusal(shown, reach, &named, lift))
    }

    /// Whether `name`'s own check runs: a launch wall with an entry and a row claiming a check,
    /// so a test that switches the row inert switches the handler's check off with it.
    pub fn binds(&self, name: &str, wall: &Wall) -> bool {
        let checked = |row: &&Row| [row.read, row.write, row.url].contains(&Checked);
        wall.binding()
            && !wall.is_empty()
            && self.0.iter().filter(checked).any(|row| row.name == name)
    }

    /// Incident: with no sandbox a Confined row ran unconfined under a launch wall. `contained`:
    /// a profile holds this call; `network`: it holds the network too, as a web entry needs.
    pub fn unconfined(
        &self,
        name: &str,
        (wall, contained, network): (&Wall, bool, bool),
        lift: &str,
    ) -> Option<String> {
        let web = wall.walls_network();
        if (contained && (network || !web)) || !wall.binding() || wall.is_empty() {
            return None;
        }
        let row = self.0.iter().find(|row| row.name == name)?;
        let open = |kind: &str| !contained || (kind == "deny_url" && web);
        let named: Vec<&str> = ([row.read, row.write, row.url]
            .into_iter()
            .zip(kinds(wall, name)))
        .filter(|(meet, (kind, has))| *meet == Confined && *has && open(kind))
        .map(|(_, (kind, _))| kind)
        .collect();
        let none = no_sandbox();
        let reach = match contained {
            true => "any address on the network, since this host's sandbox holds files but not the network, so a process connects past the proxy that holds deny_url".to_owned(),
            false => format!(
                "whatever it runs, since only a sandbox confines it and {none} has no sandbox to give it"
            ),
        };
        (!named.is_empty()).then(|| refusal(name, &reach, &named, lift))
    }

    /// A write scope binds as a launch wall's `deny_write` does, in every mode: a call whose row a
    /// sandbox confines runs nowhere when no profile holds it, yolo included (#2587).
    pub fn scope_unconfined(&self, name: &str, contained: bool) -> Option<String> {
        let row = self.0.iter().find(|row| row.name == name)?;
        (!contained && row.write == Confined).then(|| format!(
            "Denied by the write scope: `{name}` would reach past it to whatever it runs, since only a sandbox confines it and {} has no sandbox to give it. This session's write scope was set when it was launched, and it holds for the whole run in every mode: report what you needed instead.",
            no_sandbox()
        ))
    }

    pub fn effect(
        &self,
        effect: Effect,
        shown: &str,
        wall: &Wall,
        lift: &str,
    ) -> Result<(), String> {
        self.gate(effect.name(), shown, wall, lift)
            .map_or(Ok(()), Err)
    }
}

/// Invariant: a browser verb meets `deny_url` as a fetch does, for every wall: it judges each
/// address named in the call, not a redirect, a script-set location, an iframe or a port alias.
pub fn navigation(verb: &str, payload: &Map<String, Value>, wall: &Wall) -> Option<String> {
    fn named<'a>(value: &'a Value, found: &mut Vec<&'a str>) {
        match value {
            Value::String(text) => found.push(text),
            Value::Array(items) => items.iter().for_each(|item| named(item, found)),
            Value::Object(fields) => fields.values().for_each(|field| named(field, found)),
            _ => {}
        }
    }
    if !verb.starts_with("browser.") || wall.deny_url.is_empty() {
        return None;
    }
    let mut found = Vec::new();
    payload.values().for_each(|value| named(value, &mut found));
    let address = found
        .into_iter()
        .find(|text| wall.url_entry(text.trim()).is_some())?;
    Some(yi_tools::wall_refusal(verb, address.trim(), "deny_url"))
}

fn no_sandbox() -> &'static str {
    match yi_tools::Sandbox::available() {
        false => "this host, whose sandbox probe found none",
        true => "this session, which runs with no sandbox profile or in yolo mode",
    }
}

fn refusal(shown: &str, reach: &str, kinds: &[&str], lift: &str) -> String {
    let has = if kinds.len() == 1 { "has" } else { "have" };
    format!(
        "Denied by the wall: `{shown}` would reach past it to {reach}, and the wall's {} {has} entries. {lift}",
        kinds.join(" and ")
    )
}

const fn row(name: &'static str, read: Meet, write: Meet, url: Meet) -> Row {
    Row {
        name,
        read,
        write,
        url,
    }
}

const fn all(name: &'static str, meet: Meet) -> Row {
    row(name, meet, meet, meet)
}

use Meet::{Checked, Confined, Inert, Refused};

const BROWSER: Meet = Refused(
    "any web page, a local file the page loads and a download directory, through an engine started outside any sandbox",
);
const PLACE: Meet = Refused(
    "a microVM the host starts outside any sandbox profile, whose network and mounted lane the wall cannot confine",
);
const MCP: Meet = Refused(
    "whatever a server from ~/.yi/mcp.json can, since that server runs on the host with no sandbox profile",
);
const USER_PROGRAM: Meet = Refused(
    "whatever a program from ~/.yi/tools can, since it runs on the host with no sandbox profile",
);
const SEARCH: Meet =
    Refused("the search provider's excerpts of any public web page, a walled one too");
const HISTORY: Meet = Refused("every stored session's transcript on this machine");
const MEMORY_READ: Meet = Refused("what every session on this machine saved to Yi's memory store");
const NAMES_ONLY: Meet = Inert("answers with file names and counts, never a file's contents");
const SNAPSHOT: Meet = Inert(
    "writes only a snapshot to git's store, which under a launch wall leaves out every path deny_read names",
);
const FORKS_DIR: Meet =
    Inert("makes a new tree under Yi's forks directory; the model names no path");
const LENT: Meet = Refused("whatever the client that lent it reaches, which Yi cannot see");
const CONTAINER: Meet =
    Refused("the network and the whole checkout it mounts, under no sandbox profile");
const READS: Meet = Inert("reads only; it writes nothing");
const LOCAL: Meet = Inert("works on files on this machine; it fetches no address");
const NOTHING: Meet =
    Inert("it opens no file, writes nothing and fetches no address on the model's behalf");
const OWN_JOB: Meet = Inert(
    "reads, stops or releases a job by its number; what the job reaches was met when exec.spawn started it",
);
const FAMILY: Meet = Inert(
    "this session's own children, family mailbox, lease or memo: Yi's stores, naming no file or address",
);
const SCHEDULE: Meet = Inert(
    "lists, cancels or shows this session's own heartbeats and watchers; their commands were met when armed",
);
const MEMORY: Meet = Inert(
    "Yi's memory store under ~/.yi, which holds what sessions chose to save, never a file, transcript or address",
);
const ARMED: Meet = Confined;

#[rustfmt::skip]
pub static ROWS: &[Row] = &[
    row("read", Checked, READS, Checked),
    row("grep", Checked, Checked, Checked),
    row("get_context", Checked, READS, LOCAL),
    row("lsp", Checked, READS, LOCAL),
    row("write", Checked, Checked, LOCAL),
    row("edit", Checked, Checked, LOCAL),
    all("bash", Confined),
    all("ipython", Confined),
    all("spec", Confined),
    all("wait", Confined),
    all("todo", ARMED),
    all("plan", ARMED),
    row("web_search", Inert("asks the search provider; it opens no file on this machine"), NOTHING, SEARCH),
    all("answer", Inert("writes only its own draft under this session's spill directory; the model names no path")),
    all("advise", Inert("spawns one reader under this session's own wall, and shows it nothing that wall hides; the model names no path")),
    all("annotate", Inert("records a note about an earlier call in this session's own ledger; it names no path")),
    all("ask_user", Inert("asks the person and reads back the answer; it reaches no file or address")),
    all("offer", Inert("asks the user to place an offered task; it writes no file and names no path")),
    all("show", Inert("puts an address on the person's display; the model reads back the display's answer, never the file")),
    all("reload", Inert("asks the daemon to restart this project on the installed build; the model names no path")),
    all("lent:*", LENT),
    all("exec:*", USER_PROGRAM),
    all("exec.spawn", Confined),
    all("exec.tail", OWN_JOB),
    all("exec.poll", OWN_JOB),
    all("exec.kill", OWN_JOB),
    all("exec.release", OWN_JOB),
    all("tool.call", Checked),
    all("tool.list", Inert("lists the session's tool definitions")),
    row("fetch", Checked, READS, Checked),
    row("history.grep", Checked, READS, Checked),
    row("history.search", HISTORY, Inert("searches only; it writes nothing"), HISTORY),
    row("session_search", HISTORY, Inert("searches only; it writes nothing"), HISTORY),
    all("session_new", Inert("writes only a new session's own transcript in the session store; the model names no path")),
    all("browser.open", BROWSER),
    all("browser.cdp", BROWSER),
    all("browser.read", BROWSER),
    all("browser.events", BROWSER),
    all("browser.list", BROWSER),
    all("browser.close", BROWSER),
    all("place.up", PLACE),
    all("place.exec", PLACE),
    all("place.put", PLACE),
    all("place.get", PLACE),
    all("place.net", PLACE),
    all("place.logs", PLACE),
    all("place.start", PLACE),
    all("place.stop", PLACE),
    all("place.down", PLACE),
    all("place.list", PLACE),
    all("place.restart", PLACE),
    all("place.inspect", PLACE),
    all("place.stats", PLACE),
    all("place.top", PLACE),
    all("place.kill", PLACE),
    all("place.signal", PLACE),
    all("mcp.connect", MCP),
    all("rlm.run", Checked),
    all("rlm.service", Checked),
    row("rlm.merge_worktree", NAMES_ONLY, Checked, NOTHING),
    row("tree.fork", Checked, FORKS_DIR, NOTHING),
    row("tree.merge", NAMES_ONLY, Checked, NOTHING),
    row("tree.rewind", NAMES_ONLY, Checked, NOTHING),
    row("tree.start", Checked, Checked, NOTHING),
    all("tree.check", Confined),
    row("tree.head", Checked, SNAPSHOT, NOTHING),
    row("tree.log", Checked, READS, NOTHING),
    row("tree.diff", Checked, SNAPSHOT, NOTHING),
    row("tree.discard", Inert("answers only which of the tree's jobs it stopped"), Checked, NOTHING),
    all("rlm_heartbeat.create", ARMED),
    all("rlm_heartbeat.update", ARMED),
    all("rlm_watch.create", ARMED),
    all("rlm_watch.check", ARMED),
    all("rlm_heartbeat.delete", SCHEDULE),
    all("rlm_heartbeat.list", SCHEDULE),
    all("rlm_watch.cancel", SCHEDULE),
    all("rlm_watch.list", SCHEDULE),
    all("rlm_watch.show", SCHEDULE),
    all("goal.create", ARMED),
    all("goal.update", ARMED),
    all("goal.get", Inert("reads this session's own goal")),
    all("plan.op", ARMED),
    all("agent_message.send", FAMILY),
    all("agent_message.request", FAMILY),
    all("agent_message.list_agents", FAMILY),
    all("rlm.wait", FAMILY),
    all("rlm.result", FAMILY),
    all("rlm.status", FAMILY),
    all("rlm.list_subagents", FAMILY),
    all("rlm.delete_subagent", FAMILY),
    all("rlm.discard_worktree", FAMILY),
    all("rlm.interrupt", FAMILY),
    all("rlm.revoke", FAMILY),
    all("rlm.extend", FAMILY),
    all("rlm.receive", FAMILY),
    all("rlm.recall", FAMILY),
    all("rlm.remember", FAMILY),
    all("rlm.find_models", Inert("lists the model routes this session may spawn on")),
    all("model.info", Inert("describes this session's own model")),
    row("memory.read", MEMORY_READ, Inert("reads only; it writes nothing"), MEMORY_READ),
    row("memory.search", MEMORY_READ, Inert("searches only; it writes nothing"), MEMORY_READ),
    all("memory.save", MEMORY),
    all("memory.forget", MEMORY),
    all("compact.run", Inert("schedules this session's own compaction")),
    all("compact.status", Inert("reports this session's own context size")),
    all("program.done", Inert("reports this kernel program's end to its own session")),
    all("recipe.approve", Inert("asks the person to approve a recipe's planned proofs")),
    all("image.trial", Inert("asks the person, then the host builds a lane of Yi's own source")),
    row(Effect::Fork.name(), Checked, Checked, NOTHING),
    all(Effect::Container.name(), CONTAINER),
    row(Effect::LaneRemote.name(), Inert("moves only the lane's own refs; it opens no file of the checkout"), Inert("writes only the lane's refs on its remote"), Checked),
    all(Effect::McpServer.name(), MCP),
    all(Effect::Browser.name(), BROWSER),
    row(Effect::Checkpoint.name(), Checked, Inert("commits the turn's tree to Yi's checkpoint store, never the project"), NOTHING),
    row(Effect::Egress.name(), Inert("the proxy forwards network bytes and opens no file"), NOTHING, Checked),
    all(Effect::Check.name(), Confined),
];
