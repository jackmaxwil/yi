use serde_json::Value;
use yi_types::url::Url;

use super::{FetchError, Resolver};

/// One row of the `yi://tools` index: the tool's name, the first line of its description, and
/// whether its table entry carries the whole schema or only the shape.
pub struct ToolRow {
    pub name: String,
    pub whole: bool,
    pub summary: String,
}

/// The session's own tool table behind `yi://tools`. Composition attaches one; a reader without
/// one is told what is missing rather than served an empty index.
pub trait ToolIndex: Send + Sync {
    fn rows(&self) -> Vec<ToolRow>;
}

/// One served document: the tool's guide prose, and its full schema when the table defers it.
struct ToolDoc {
    name: &'static str,
    prose: fn() -> String,
    schema: Option<fn() -> Value>,
}

/// Invariant: every tool whose description names `yi://tools/<name>` has a row here; the
/// request-budget test reads each pointer back through the session's own `read`.
const TOOL_DOCS: [ToolDoc; 14] = [
    ToolDoc {
        name: "advise",
        prose: || crate::advise::GUIDE.to_owned(),
        schema: Some(crate::advise::schema),
    },
    ToolDoc {
        name: "annotate",
        prose: || crate::annotate::GUIDE.to_owned(),
        schema: Some(crate::annotate::schema),
    },
    ToolDoc {
        name: "answer",
        prose: || crate::answer::GUIDE.to_owned(),
        schema: None,
    },
    ToolDoc {
        name: "ask_user",
        prose: || crate::ask_user::ASK_USER_GUIDE.to_owned(),
        schema: Some(crate::ask_user::schema),
    },
    ToolDoc {
        name: "edit",
        prose: || yi_tools::hashline::tool::EDIT_GUIDE.to_owned(),
        schema: None,
    },
    ToolDoc {
        name: "get_context",
        prose: || yi_tools::GET_CONTEXT_GUIDE.to_owned(),
        schema: Some(yi_tools::get_context_schema),
    },
    ToolDoc {
        name: "offer",
        prose: || crate::session_tools::OFFER_GUIDE.to_owned(),
        schema: Some(crate::session_tools::offer_schema),
    },
    ToolDoc {
        name: "plan",
        prose: || crate::plan::tool::GUIDE.to_owned(),
        schema: Some(crate::plan::tool::schema),
    },
    ToolDoc {
        name: "session_new",
        prose: || crate::session_tools::SESSION_NEW_GUIDE.to_owned(),
        schema: Some(crate::session_tools::new_session_schema),
    },
    ToolDoc {
        name: "session_search",
        prose: || crate::session_tools::SESSION_SEARCH_GUIDE.to_owned(),
        schema: Some(crate::session_tools::search_schema),
    },
    ToolDoc {
        name: "show",
        prose: crate::show::guide,
        schema: Some(crate::show::schema),
    },
    ToolDoc {
        name: "todo",
        prose: || crate::todo::tool::GUIDE.to_owned(),
        schema: None,
    },
    ToolDoc {
        name: "wait",
        prose: || crate::wait::GUIDE.to_owned(),
        schema: Some(crate::wait::schema),
    },
    ToolDoc {
        name: "web_search",
        prose: || crate::web_search::GUIDE.to_owned(),
        schema: Some(crate::web_search::schema),
    },
];

fn doc(name: &str) -> Option<&'static ToolDoc> {
    TOOL_DOCS.iter().find(|doc| doc.name == name)
}

fn schema_text(schema: &Value) -> String {
    serde_json::to_string_pretty(schema).unwrap_or_default()
}

fn guide_text(doc: &ToolDoc) -> String {
    let prose = (doc.prose)();
    match doc.schema {
        Some(schema) => format!(
            "{prose}\n\nEvery parameter, documented:\n{}",
            schema_text(&(schema)())
        ),
        None => prose,
    }
}

impl Resolver {
    pub fn with_home(mut self, home: std::path::PathBuf) -> Self {
        self.home = Some(home);
        self
    }

    pub fn with_tool_index(mut self, index: std::sync::Arc<dyn ToolIndex>) -> Self {
        self.tool_index = Some(index);
        self
    }

    pub(super) fn tool_index(&self) -> Option<&std::sync::Arc<dyn ToolIndex>> {
        self.tool_index.as_ref()
    }

    /// `yi://tools` the session's tool index, `yi://tools/<name>` a tool guide and
    /// `yi://tools/<name>/schema` its full schema; `yi://skills` every skill in full.
    pub(super) fn resolve_docs(&self, url: &Url) -> Result<(String, String), FetchError> {
        let not_found = |what: String| FetchError::NotFound {
            url: url.to_string(),
            what,
        };
        if url.path() == "skills" {
            let deny = &self.wall().deny_read;
            let index = crate::skills::index_text(self.workspace(), self.home(), deny);
            return Ok((index, "skill-index".to_owned()));
        }
        if url.path() == "tools" {
            return self.tools_index(url);
        }
        match url.path().split_once('/') {
            Some(("tools", address)) => {
                let (name, file) = address.split_once('/').unwrap_or((address, ""));
                let Some(doc) = doc(name) else {
                    let names: Vec<&str> = TOOL_DOCS.iter().map(|doc| doc.name).collect();
                    return Err(not_found(format!(
                        "a guide for {name}; guides exist for {}, and every other tool's description is whole",
                        names.join(", ")
                    )));
                };
                match (file, doc.schema) {
                    ("", _) => Ok((guide_text(doc), "tool-guide".to_owned())),
                    ("schema", Some(schema)) => Ok((schema_text(&schema()), "tool-schema".to_owned())),
                    ("schema", None) => Err(not_found(format!(
                        "a schema for {name}; its description is whole"
                    ))),
                    (other, _) => Err(FetchError::BadAddress {
                        url: url.to_string(),
                        detail: format!(
                            "{other} is not part of a tool address; use yi://tools/{name} or yi://tools/{name}/schema"
                        ),
                    }),
                }
            }
            Some(("skills", address)) => {
                let (name, file) = address.split_once('/').unwrap_or((address, ""));
                let skills = crate::skills::discover(self.workspace(), self.home());
                let skill = skills
                    .iter()
                    .find(|skill| skill.name == name)
                    .ok_or_else(|| not_found(format!("skill {name}")))?;
                let mut path = skill.path.clone();
                if !file.is_empty() {
                    if !crate::tarball::stays_inside(file) {
                        return Err(FetchError::BadAddress {
                            url: url.to_string(),
                            detail: format!("{file} is not a path under the skill's directory"),
                        });
                    }
                    path.set_file_name(file);
                }
                super::read_text(url, &path, self.workspace(), &self.wall().deny_read)
                    .map(|text| (text, "skill".to_owned()))
            }
            _ => Err(FetchError::BadAddress {
                url: url.to_string(),
                detail: "a yi address is yi://tools, yi://tools/<name>, yi://tools/<name>/schema, yi://skills, yi://skills/<name> or yi://skills/<name>/<file>".to_owned(),
            }),
        }
    }

    /// The session's own tool table, read through the [`ToolIndex`] seam: what each tool is,
    /// and whether its table entry carries the whole schema or only the shape.
    fn tools_index(&self, url: &Url) -> Result<(String, String), FetchError> {
        let Some(index) = self.tool_index() else {
            return Err(super::unsupported(url, "a session tool table"));
        };
        let mut whole = String::new();
        let mut shaped = String::new();
        for row in index.rows() {
            let line = format!("- {}: {}\n", row.name, row.summary);
            if row.whole {
                whole.push_str(&line);
            } else {
                shaped.push_str(&line);
            }
        }
        Ok((
            format!(
                "# tools\n\nWhole: the table carries every parameter's prose.\n{whole}\nShape only: read(\"yi://tools/<name>\") for the parameter prose, or yi://tools/<name>/schema for the schema.\n{shaped}"
            ),
            "tool-index".to_owned(),
        ))
    }
}
