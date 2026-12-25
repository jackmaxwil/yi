use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use serde_json::Value;

pub const GRACE: Duration = Duration::from_secs(2);
pub const START: Duration = Duration::from_secs(30);
pub const TIMEOUT: Duration = Duration::from_secs(10);
pub const QUEUE: usize = 256;
/// The method a server is asked for a file's problems by.
pub const PULL: &str = "textDocument/diagnostic";
pub const MORE_BINS: &[&str] = &["/opt/homebrew/bin", "/usr/local/bin"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Generation(pub u64);

impl Generation {
    pub fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RequestId(pub u64);

impl RequestId {
    pub fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocumentVersion(pub i64);

impl DocumentVersion {
    pub fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustProfile {
    Restricted,
    Convenient,
}

#[derive(Debug)]
pub struct Language {
    pub server: &'static str,
    pub language: &'static str,
    pub id: &'static str,
    pub quiescent: bool,
    pub extensions: &'static [&'static str],
    pub program: &'static str,
    pub args: &'static [&'static str],
    pub inherit: &'static [&'static str],
    pub offline: fn(TrustProfile) -> &'static [(&'static str, &'static str)],
    pub options: fn(TrustProfile) -> Value,
}

#[derive(Debug)]
pub struct CustomLanguage {
    pub server: String,
    pub language: String,
    pub id: String,
    pub quiescent: bool,
    pub extensions: Vec<String>,
    pub program: String,
    pub args: Vec<String>,
    pub inherit: Vec<String>,
    pub offline: Vec<(String, String)>,
    pub options: Option<Value>,
    pub restricted_options: Option<Value>,
    pub convenient_options: Option<Value>,
}

#[derive(Clone)]
pub enum LanguageRef {
    Builtin(&'static Language),
    Custom(std::sync::Arc<CustomLanguage>),
}

impl LanguageRef {
    pub fn server(&self) -> &str {
        match self {
            Self::Builtin(language) => language.server,
            Self::Custom(language) => &language.server,
        }
    }

    pub fn language(&self) -> &str {
        match self {
            Self::Builtin(language) => language.language,
            Self::Custom(language) => &language.language,
        }
    }

    pub fn id(&self) -> &str {
        match self {
            Self::Builtin(language) => language.id,
            Self::Custom(language) => &language.id,
        }
    }

    /// The protocol's name for the language of `path`: one server may serve several.
    pub fn id_for(&self, path: &str) -> &str {
        let extension = std::path::Path::new(path).extension();
        match (self, extension.and_then(|extension| extension.to_str())) {
            (Self::Builtin(_), Some("tsx")) => "typescriptreact",
            (Self::Builtin(_), Some("jsx")) => "javascriptreact",
            (Self::Builtin(_), Some("m")) => "objective-c",
            (Self::Builtin(_), Some("mm")) => "objective-cpp",
            _ => self.id(),
        }
    }

    pub fn quiescent(&self) -> bool {
        match self {
            Self::Builtin(language) => language.quiescent,
            Self::Custom(language) => language.quiescent,
        }
    }

    pub fn has_extension(&self, extension: &str) -> bool {
        match self {
            Self::Builtin(language) => language.extensions.contains(&extension),
            Self::Custom(language) => language.extensions.iter().any(|held| held == extension),
        }
    }

    pub fn extensions(&self) -> Vec<&str> {
        match self {
            Self::Builtin(language) => language.extensions.to_vec(),
            Self::Custom(language) => language.extensions.iter().map(String::as_str).collect(),
        }
    }

    pub fn program(&self) -> &str {
        match self {
            Self::Builtin(language) => language.program,
            Self::Custom(language) => &language.program,
        }
    }

    pub fn args(&self) -> Vec<String> {
        match self {
            Self::Builtin(language) => language.args.iter().map(|arg| (*arg).to_owned()).collect(),
            Self::Custom(language) => language.args.clone(),
        }
    }

    pub fn inherit(&self) -> Vec<String> {
        match self {
            Self::Builtin(language) => language
                .inherit
                .iter()
                .map(|key| (*key).to_owned())
                .collect(),
            Self::Custom(language) => language.inherit.clone(),
        }
    }

    pub fn offline(&self, trust: TrustProfile) -> Vec<(String, String)> {
        match self {
            Self::Builtin(language) => (language.offline)(trust)
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
            Self::Custom(language) => match trust {
                TrustProfile::Restricted => language.offline.clone(),
                TrustProfile::Convenient => Vec::new(),
            },
        }
    }

    pub fn options(&self, trust: TrustProfile) -> Value {
        match self {
            Self::Builtin(language) => (language.options)(trust),
            Self::Custom(language) => match trust {
                TrustProfile::Restricted => language
                    .restricted_options
                    .clone()
                    .or_else(|| language.options.clone())
                    .unwrap_or(Value::Null),
                TrustProfile::Convenient => language
                    .convenient_options
                    .clone()
                    .or_else(|| language.options.clone())
                    .unwrap_or(Value::Null),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncKind {
    Full,
    Incremental,
}

pub fn sync_kind(result: &Value) -> SyncKind {
    let capabilities = result.get("capabilities");
    let change = capabilities.and_then(|caps| {
        caps.get("textDocumentSync").map(|sync| {
            sync.get("change")
                .unwrap_or(sync)
                .as_u64()
                .unwrap_or_default()
        })
    });
    match change {
        Some(2) => SyncKind::Incremental,
        _ => SyncKind::Full,
    }
}

#[derive(Debug, Default)]
pub struct Stats {
    pub can: Vec<&'static str>,
    pub answered: u64,
    pub slowest: Duration,
    pub late: u64,
    pub cut: Option<String>,
}

pub enum Shown<'a> {
    Missing,
    Starting,
    Ready(&'a Stats),
    Failed(&'a str, &'a Stats),
}

pub enum State {
    Starting,
    Ready,
    Failed(String),
}

pub struct Doc {
    pub version: DocumentVersion,
    pub text: String,
}

pub struct Pending {
    pub ask: Ask,
    pub sent: Instant,
}

impl Pending {
    pub fn due(&self) -> Option<Instant> {
        self.sent.checked_add(self.ask.limit())
    }
}

pub enum Out {
    Note(&'static str, Value),
    Call(Ask, Value),
}

#[derive(Clone)]
pub struct Registration {
    pub id: String,
    pub options: Value,
}

pub struct Server {
    pub lang: LanguageRef,
    pub generation: Generation,
    pub child: std::process::Child,
    pub to: std::sync::mpsc::SyncSender<Vec<u8>>,
    pub state: State,
    pub sync: SyncKind,
    pub stats: Stats,
    pub capabilities: Value,
    pub registrations: BTreeMap<String, Vec<Registration>>,
    pub unsupported: BTreeSet<String>,
    pub next: RequestId,
    pub pending: BTreeMap<RequestId, Pending>,
    pub held: Vec<Out>,
    pub docs: BTreeMap<String, Doc>,
    pub idle: bool,
    pub said: std::sync::mpsc::Receiver<String>,
    pub(crate) _watch: crate::server::Watch,
}

pub enum Event<C> {
    Cmd(C),
    Done,
    Message(Generation, Value),
    Ended(Generation, End),
}

pub enum End {
    Read(crate::protocol::ReadError),
    Write(std::io::Error),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Spot {
    pub path: String,
    pub line: usize,
    pub col: usize,
}

impl Spot {
    pub fn id(&self) -> String {
        format!("{}:{}:{}", self.path, self.line, self.col)
    }
}

#[derive(Debug, Clone)]
pub enum Ask {
    Initialize,
    Hover(Spot),
    Definition(Spot),
    References(Spot),
    Hints(String),
    PullDiagnostics(String),
    Fixes(Spot),
    Rename { spot: Spot, new_name: String },
}

impl Ask {
    pub fn method(&self) -> &'static str {
        match self {
            Ask::Initialize => "initialize",
            Ask::Hover(_) => "textDocument/hover",
            Ask::Definition(_) => "textDocument/definition",
            Ask::References(_) => "textDocument/references",
            Ask::Hints(_) => "textDocument/inlayHint",
            Ask::PullDiagnostics(_) => "textDocument/diagnostic",
            Ask::Fixes(_) => "textDocument/codeAction",
            Ask::Rename { .. } => "textDocument/rename",
        }
    }

    pub fn path(&self) -> Option<&str> {
        match self {
            Ask::Initialize => None,
            Ask::Hints(path) | Ask::PullDiagnostics(path) => Some(path.as_str()),
            Ask::Hover(s) | Ask::Definition(s) | Ask::References(s) | Ask::Fixes(s) => {
                Some(s.path.as_str())
            }
            Ask::Rename { spot, .. } => Some(spot.path.as_str()),
        }
    }

    pub fn supersedes(&self, older: &Ask) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(older)
            && self.path().is_some()
            && self.path() == older.path()
    }

    pub fn limit(&self) -> Duration {
        match self {
            Ask::Initialize => START,
            _ => TIMEOUT,
        }
    }
}

pub fn can_do(result: &Value) -> Vec<&'static str> {
    const CAN_DO: &[(&str, &str)] = &[
        ("hoverProvider", "Hover"),
        ("definitionProvider", "Go to definition"),
        ("referencesProvider", "Find references"),
        ("renameProvider", "Rename"),
        ("documentFormattingProvider", "Format"),
        ("inlayHintProvider", "Type hints"),
        ("codeActionProvider", "Quick fixes"),
    ];
    let caps = result.get("capabilities");
    let has = |key: &str| {
        caps.and_then(|c| c.get(key))
            .is_some_and(|v| !v.is_null() && v != &Value::Bool(false))
    };
    let named = CAN_DO
        .iter()
        .filter(|(key, _)| has(key))
        .map(|(_, name)| *name);
    std::iter::once("Problems").chain(named).collect()
}
