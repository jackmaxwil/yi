use yi_types::url::Url;

use super::{FetchError, Resolver};

type Guide = fn() -> String;

/// Invariant: every tool whose description names `yi://tools/<name>` has a row here; the
/// request-budget test reads each pointer back through the session's own `read`.
const TOOL_GUIDES: [(&str, Guide); 8] = [
    ("annotate", || crate::annotate::GUIDE.to_owned()),
    ("edit", || yi_tools::hashline::tool::EDIT_GUIDE.to_owned()),
    ("get_context", || yi_tools::GET_CONTEXT_GUIDE.to_owned()),
    ("plan", plan_guide),
    ("todo", || crate::todo::tool::GUIDE.to_owned()),
    ("ask_user", || crate::ask_user::ASK_USER_GUIDE.to_owned()),
    ("answer", || crate::answer::GUIDE.to_owned()),
    ("show", || crate::show::GUIDE.to_owned()),
];

fn plan_guide() -> String {
    let fields = serde_json::to_string_pretty(&crate::plan::tool::schema()).unwrap_or_default();
    format!(
        "{}\n\nEvery parameter, documented:\n{fields}",
        crate::plan::tool::GUIDE
    )
}

impl Resolver {
    /// `yi://tools/<name>` serves a deferred tool guide, `yi://skills` every skill in full,
    /// `yi://skills/<name>` its SKILL.md and `yi://skills/<name>/<file>` a file beside it.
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
        match url.path().split_once('/') {
            Some(("tools", name)) => TOOL_GUIDES
                .iter()
                .find(|(tool, _)| *tool == name)
                .map(|(_, guide)| (guide(), "tool-guide".to_owned()))
                .ok_or_else(|| {
                    let names: Vec<&str> = TOOL_GUIDES.iter().map(|(tool, _)| *tool).collect();
                    not_found(format!(
                        "a guide for {name}; guides exist for {}, and every other tool's description is whole",
                        names.join(", ")
                    ))
                }),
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
                detail: "a yi address is yi://tools/<name>, yi://skills, yi://skills/<name> or yi://skills/<name>/<file>".to_owned(),
            }),
        }
    }
}
