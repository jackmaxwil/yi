//! The add-an-MCP-server walkthrough: four steps (kind, address, name, review) drawn as a few
//! lines of guidance plus clickable rows, so a pointer can finish it and a keyboard can too.

use serde_json::Value;
use yi_runtime::manage::safe_target;
use yi_types::manage::{ManageAction, ManageKind};
use yi_types::mcp::{config_entry, valid_name};

use crate::keymap::KeyCodeValue;
use crate::manage::Ask;

pub const HEADER_LINES: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Source,
    Value,
    Name,
    Review,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Url,
    Command,
    Json,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Move {
    Stay,
    Cancel,
    Add(Ask),
}

#[derive(Debug, Clone)]
pub struct Wizard {
    stage: Stage,
    source: Source,
    text: String,
    typed: String,
    target: String,
    shown: String,
    name: String,
    starts_program: bool,
    pub cursor: usize,
    error: Option<String>,
}

impl Default for Wizard {
    fn default() -> Self {
        Self {
            stage: Stage::Source,
            source: Source::Url,
            text: String::new(),
            typed: String::new(),
            target: String::new(),
            shown: String::new(),
            name: String::new(),
            starts_program: false,
            cursor: 0,
            error: None,
        }
    }
}

fn tidy(word: &str) -> String {
    let word = word.rsplit('/').next().unwrap_or(word);
    let word = word.split('@').next().unwrap_or(word);
    let word = ["mcp-server-", "server-", "mcp-"]
        .iter()
        .find_map(|prefix| word.strip_prefix(prefix))
        .unwrap_or(word);
    let word = word.strip_suffix("-mcp").unwrap_or(word);
    let word: String = (word.chars())
        .map(|ch| match ch {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '_' | '-' => ch,
            _ => '-',
        })
        .collect();
    word.trim_start_matches(['.', '-']).to_owned()
}

fn suggest(source: Source, target: &str) -> String {
    let name = match source {
        Source::Url => {
            let host = target.split("://").nth(1).unwrap_or(target);
            let host = host.split(['/', ':', '?']).next().unwrap_or(host);
            let labels: Vec<&str> = host.split('.').collect();
            let core = labels.len().saturating_sub(1);
            labels
                .iter()
                .take(core.max(1))
                .rev()
                .find(|label| !matches!(**label, "www" | "mcp" | "api"))
                .or(labels.first())
                .map_or(String::new(), |label| tidy(label))
        }
        Source::Command | Source::Json => target
            .split_whitespace()
            .rfind(|word| !word.starts_with('-') && !word.starts_with('~') && !word.contains('"'))
            .map_or(String::new(), tidy),
    };
    if name.is_empty() {
        "server".to_owned()
    } else {
        name
    }
}

struct Parsed {
    target: String,
    shown: String,
    name: String,
    starts_program: bool,
}

/// The kind picked only checks which spelling was given: the entry comes from
/// [`yi_types::mcp::config_entry`], the same reader `yi mcp add` writes with.
fn parse(source: Source, text: &str) -> Result<Parsed, String> {
    let json = text.trim_start().starts_with('{');
    let wrong = match source {
        Source::Url if json || !text.contains("://") => {
            Some("a web address starts with https:// and has no spaces")
        }
        Source::Command if json || text.contains("://") => {
            Some("type the program and its arguments, like npx -y some-server")
        }
        Source::Json if !json => Some("paste JSON: it starts with {"),
        _ => None,
    };
    if let Some(why) = wrong {
        return Err(why.to_owned());
    }
    let (name, entry) = config_entry(text)?;
    if let Some(url) = entry.get("url").and_then(Value::as_str) {
        return Ok(Parsed {
            target: entry.to_string(),
            shown: safe_target(url),
            name: name.unwrap_or_else(|| suggest(Source::Url, url)),
            starts_program: false,
        });
    }
    let strings = |key: &str| -> Vec<String> {
        match entry.get(key) {
            Some(Value::Array(list)) => list
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            Some(Value::Object(map)) => map.keys().cloned().collect(),
            _ => Vec::new(),
        }
    };
    let command = entry
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let line = std::iter::once(command.to_owned())
        .chain(strings("args"))
        .collect::<Vec<_>>()
        .join(" ");
    let env = strings("env");
    let shown = if env.is_empty() {
        line.clone()
    } else {
        format!("{line} with {} set", env.join(", "))
    };
    Ok(Parsed {
        target: entry.to_string(),
        shown,
        name: name.unwrap_or_else(|| suggest(Source::Command, &line)),
        starts_program: true,
    })
}

impl Wizard {
    fn typing(&self) -> bool {
        matches!(self.stage, Stage::Value | Stage::Name)
    }

    fn step(&self) -> usize {
        match self.stage {
            Stage::Source => 1,
            Stage::Value => 2,
            Stage::Name => 3,
            Stage::Review => 4,
        }
    }

    pub fn header(&self) -> [String; HEADER_LINES] {
        let title = format!(" Add an MCP server · step {} of 4", self.step());
        let typed = format!("   ▸ {}▌", self.text);
        let hint = |text: &str| self.error.clone().unwrap_or_else(|| format!("   {text}"));
        let (a, b, c) = match (self.stage, self.source) {
            (Stage::Source, _) => (
                " What kind of server is it?".to_owned(),
                "   A web address is the easiest and the safest.".to_owned(),
                String::new(),
            ),
            (Stage::Value, Source::Url) => (
                " Paste the server's web address.".to_owned(),
                typed,
                hint("for example https://mcp.example.com/mcp"),
            ),
            (Stage::Value, Source::Command) => (
                " Type the command that starts it.".to_owned(),
                typed,
                hint("for example npx -y @modelcontextprotocol/server-filesystem ~/Documents"),
            ),
            (Stage::Value, Source::Json) => (
                " Paste the JSON from the server's README.".to_owned(),
                typed,
                hint("one server, with \"command\" or \"url\" in it"),
            ),
            (Stage::Name, _) => (
                " Pick a short name for it.".to_owned(),
                typed,
                hint("letters, digits, - _ and . only: it is how you refer to it"),
            ),
            (Stage::Review, _) => {
                let action = if self.starts_program {
                    format!(
                        "   Starts on this computer: {} (only add programs you trust)",
                        self.shown
                    )
                } else {
                    format!("   Connects to: {}", self.shown)
                };
                (
                    " Ready. Nothing is written until you press Add.".to_owned(),
                    format!("   Name: {}", self.name),
                    action,
                )
            }
        };
        [title, a, b, c]
    }

    /// (label, help) of the rows under the header, in the order a press on row `n` resolves.
    pub fn rows(&self) -> Vec<(String, String)> {
        let row = |label: &str, help: &str| (label.to_owned(), help.to_owned());
        match self.stage {
            Stage::Source => vec![
                row(
                    "A web address (remote server)",
                    "Most hosted servers: paste the https:// address they gave you.",
                ),
                row(
                    "A command (runs on this computer)",
                    "A program like npx or uvx that starts the server. It runs with your permissions.",
                ),
                row(
                    "Pasted JSON (from a README)",
                    "The mcpServers snippet many READMEs show. One server at a time.",
                ),
                row("Cancel", "Close this without adding anything."),
            ],
            Stage::Value => vec![
                row("Continue ›", "Check what you typed and go on."),
                row("‹ Back", "Pick a different kind of server."),
                row("Cancel", "Close this without adding anything."),
            ],
            Stage::Name => vec![
                row("Continue ›", "Review before anything is written."),
                row("‹ Back", "Change the address or command."),
                row("Cancel", "Close this without adding anything."),
            ],
            Stage::Review => vec![
                row(
                    "Add this server",
                    "Writes it to ~/.yi/mcp.json, enabled, ready to probe.",
                ),
                row("‹ Back", "Change the name."),
                row("Cancel", "Close this without adding anything."),
            ],
        }
    }

    pub fn len(&self) -> usize {
        self.rows().len()
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn hint(&self) -> &'static str {
        if self.typing() {
            " type or paste · enter continues · esc goes back · or click a row"
        } else {
            " ↑↓ move · enter picks · esc goes back · or click a row"
        }
    }

    fn go(&mut self, stage: Stage, text: String) {
        self.stage = stage;
        self.text = text;
        self.cursor = 0;
        self.error = None;
    }

    fn back(&mut self) -> Move {
        match self.stage {
            Stage::Source => return Move::Cancel,
            Stage::Value => self.go(Stage::Source, String::new()),
            Stage::Name => {
                self.go(Stage::Value, self.typed.clone());
            }
            Stage::Review => self.go(Stage::Name, self.name.clone()),
        }
        Move::Stay
    }

    fn forward(&mut self) -> Move {
        match self.stage {
            Stage::Source => {}
            Stage::Value => match parse(self.source, &self.text) {
                Ok(parsed) => {
                    self.typed = self.text.clone();
                    (self.target, self.shown) = (parsed.target, parsed.shown);
                    self.starts_program = parsed.starts_program;
                    self.go(Stage::Name, parsed.name);
                }
                Err(why) => self.error = Some(format!("   ✕ {why}")),
            },
            Stage::Name => {
                let name = self.text.trim().to_owned();
                if valid_name(&name) {
                    self.name = name;
                    self.go(Stage::Review, String::new());
                } else {
                    self.error =
                        Some("   ✕ use letters, digits, - _ and . with no spaces".to_owned());
                }
            }
            Stage::Review => {
                return Move::Add(Ask {
                    kind: ManageKind::Mcp,
                    id: self.name.clone(),
                    action: ManageAction::Add,
                    target: Some(self.target.clone()),
                });
            }
        }
        Move::Stay
    }

    /// Row `index` pressed: the same as moving to it and pressing enter.
    pub fn press(&mut self, index: usize) -> Move {
        if self.stage == Stage::Source {
            let picked = [Source::Url, Source::Command, Source::Json]
                .get(index)
                .copied();
            return match picked {
                Some(source) => {
                    self.source = source;
                    self.go(Stage::Value, String::new());
                    Move::Stay
                }
                None => Move::Cancel,
            };
        }
        match index {
            0 => self.forward(),
            1 => self.back(),
            _ => Move::Cancel,
        }
    }

    pub fn paste(&mut self, text: &str) {
        if self.typing() {
            let line = if self.source == Source::Json && self.stage == Stage::Value {
                text.split_whitespace().collect::<Vec<_>>().join(" ")
            } else {
                text.lines().next().unwrap_or_default().to_owned()
            };
            self.text.push_str(&line);
            self.error = None;
        }
    }

    pub fn key(&mut self, key: KeyCodeValue) -> Move {
        let last = self.len().saturating_sub(1);
        match key {
            KeyCodeValue::Esc => return self.back(),
            KeyCodeValue::Up => self.cursor = self.cursor.saturating_sub(1),
            KeyCodeValue::Down | KeyCodeValue::Tab => {
                self.cursor = self.cursor.saturating_add(1).min(last)
            }
            KeyCodeValue::Enter => return self.press(self.cursor),
            KeyCodeValue::Backspace if self.typing() => {
                self.text.pop();
                self.error = None;
            }
            KeyCodeValue::Char(ch) if self.typing() => {
                self.text.push(ch);
                self.error = None;
            }
            KeyCodeValue::Space if self.typing() => self.text.push(' '),
            KeyCodeValue::Char(digit @ '1'..='3') if self.stage == Stage::Source => {
                let index = usize::from(u8::try_from(digit).unwrap_or(b'1') - b'1');
                return self.press(index);
            }
            _ => {}
        }
        Move::Stay
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_in(wizard: &mut Wizard, text: &str) {
        for ch in text.chars() {
            wizard.key(if ch == ' ' {
                KeyCodeValue::Space
            } else {
                KeyCodeValue::Char(ch)
            });
        }
    }

    fn added(wizard: &mut Wizard) -> Option<Ask> {
        match wizard.press(0) {
            Move::Add(ask) => Some(ask),
            Move::Stay | Move::Cancel => None,
        }
    }

    #[test]
    fn a_web_address_walks_through_with_clicks_and_suggests_a_name() {
        let mut wizard = Wizard::default();
        assert_eq!(wizard.press(0), Move::Stay);
        wizard.paste("https://mcp.linear.app/sse?token=secret");
        wizard.press(0);
        assert!(
            wizard.header()[2].contains("linear"),
            "{:?}",
            wizard.header()
        );
        wizard.press(0);
        let review = wizard.header().join("\n");
        assert!(review.contains("Name: linear") && review.contains("https://mcp.linear.app/sse"));
        assert!(!review.contains("secret"), "{review}");
        let ask = added(&mut wizard);
        assert_eq!(ask.as_ref().map(|ask| ask.id.as_str()), Some("linear"));
        let written = ask.and_then(|ask| ask.target).unwrap_or_default();
        assert_eq!(
            config_entry(&written).map(|(_, entry)| entry),
            Ok(serde_json::json!({"url": "https://mcp.linear.app/sse?token=secret"}))
        );
    }

    #[test]
    fn a_command_is_named_from_its_package_and_the_review_warns_it_starts_a_program() {
        let mut wizard = Wizard::default();
        wizard.press(1);
        type_in(
            &mut wizard,
            "npx -y @modelcontextprotocol/server-filesystem ~/Documents",
        );
        wizard.press(0);
        assert!(
            wizard.header()[2].contains("filesystem"),
            "{:?}",
            wizard.header()
        );
        wizard.press(0);
        assert!(wizard.header()[3].contains("Starts on this computer"));
    }

    #[test]
    fn a_readme_snippet_gives_its_own_name_and_review_hides_env_values() {
        let mut wizard = Wizard::default();
        wizard.press(2);
        wizard.paste("{\n \"mcpServers\": {\"files\": {\"command\": \"npx\", \"args\": [\"-y\", \"pkg\"],\n \"env\": {\"TOKEN\": \"hunter2\"}}}\n}");
        wizard.press(0);
        wizard.press(0);
        let review = wizard.header().join("\n");
        assert!(
            review.contains("Name: files") && review.contains("npx -y pkg"),
            "{review}"
        );
        assert!(
            !review.contains("hunter2") && review.contains("with TOKEN set"),
            "{review}"
        );
        let ask = added(&mut wizard);
        assert!(
            ask.and_then(|ask| ask.target)
                .is_some_and(|text| text.contains("hunter2"))
        );
    }

    #[test]
    fn bad_input_stays_on_its_step_and_says_why_and_back_and_cancel_work() {
        let mut wizard = Wizard::default();
        wizard.press(0);
        type_in(&mut wizard, "not a url");
        wizard.press(0);
        assert!(
            wizard.header()[3].contains("https://"),
            "{:?}",
            wizard.header()
        );
        assert_eq!(wizard.press(1), Move::Stay);
        assert!(wizard.header()[0].contains("step 1"));
        assert_eq!(wizard.press(3), Move::Cancel);
        assert_eq!(wizard.key(KeyCodeValue::Esc), Move::Cancel);
    }

    #[test]
    fn a_name_with_a_space_is_refused() {
        let mut wizard = Wizard::default();
        wizard.press(0);
        wizard.paste("https://a.example/mcp");
        wizard.press(0);
        type_in(&mut wizard, " x");
        wizard.press(0);
        assert!(wizard.header()[3].contains("no spaces"));
    }
}
