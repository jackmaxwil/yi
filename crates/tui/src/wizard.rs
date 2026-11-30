//! The add-an-MCP-server walkthrough: four steps (kind, address, name, review) drawn as a few
//! lines of guidance plus clickable rows, so a pointer can finish it and a keyboard can too.

use serde_json::Value;
use yi_runtime::manage::safe_target;
use yi_types::manage::{ManageAction, ManageKind};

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
            target: String::new(),
            shown: String::new(),
            name: String::new(),
            starts_program: false,
            cursor: 0,
            error: None,
        }
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
}

fn tidy(word: &str) -> String {
    let word = word.rsplit('/').next().unwrap_or(word);
    let word = word.split('@').next().unwrap_or(word);
    let word = ["mcp-server-", "server-", "mcp-"]
        .iter()
        .find_map(|prefix| word.strip_prefix(prefix))
        .unwrap_or(word);
    let word = word.strip_suffix("-mcp").unwrap_or(word);
    word.chars()
        .map(|ch| if valid_name(&ch.to_string()) { ch } else { '-' })
        .collect()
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
    name: Option<String>,
    starts_program: bool,
}

fn from_entry(entry: &Value, name: Option<String>) -> Result<Parsed, String> {
    let compact = entry.to_string();
    if let Some(url) = entry.get("url").and_then(Value::as_str) {
        return Ok(Parsed {
            target: compact,
            shown: safe_target(url),
            name,
            starts_program: false,
        });
    }
    let Some(command) = entry.get("command").and_then(Value::as_str) else {
        return Err("that JSON has no \"command\" or \"url\" to connect with".to_owned());
    };
    let args: Vec<&str> = entry
        .get("args")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    Ok(Parsed {
        target: compact,
        shown: std::iter::once(command)
            .chain(args)
            .collect::<Vec<_>>()
            .join(" "),
        name,
        starts_program: true,
    })
}

fn parse(source: Source, text: &str) -> Result<Parsed, String> {
    let text = text.trim();
    match source {
        Source::Url => {
            let web = text.starts_with("https://") || text.starts_with("http://");
            if !web || text.contains(char::is_whitespace) {
                return Err("a web address starts with https:// and has no spaces".to_owned());
            }
            Ok(Parsed {
                target: text.to_owned(),
                shown: safe_target(text),
                name: None,
                starts_program: false,
            })
        }
        Source::Command => {
            if text.is_empty() || text.starts_with('{') || text.contains("://") {
                return Err(
                    "type the program and its arguments, like npx -y some-server".to_owned(),
                );
            }
            Ok(Parsed {
                target: text.to_owned(),
                shown: text.to_owned(),
                name: None,
                starts_program: true,
            })
        }
        Source::Json => {
            let value: Value = serde_json::from_str(text)
                .map_err(|error| format!("that is not valid JSON: {error}"))?;
            let wrapped = ["mcpServers", "servers"]
                .iter()
                .find_map(|key| value.get(*key))
                .and_then(Value::as_object);
            match wrapped {
                Some(map) if map.len() == 1 => map
                    .iter()
                    .next()
                    .map_or(Err("empty".to_owned()), |(name, entry)| {
                        from_entry(entry, Some(name.clone()))
                    }),
                Some(_) => Err("paste one server at a time: that snippet lists several".to_owned()),
                None => from_entry(&value, None),
            }
        }
    }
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
                self.go(Stage::Value, self.target.clone());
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
                    let name = parsed
                        .name
                        .unwrap_or_else(|| suggest(self.source, &parsed.target));
                    (self.target, self.shown) = (parsed.target, parsed.shown);
                    self.starts_program = parsed.starts_program;
                    self.go(Stage::Name, name);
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
        assert_eq!(
            ask.and_then(|ask| ask.target).as_deref(),
            Some("https://mcp.linear.app/sse?token=secret")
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
        assert!(!review.contains("hunter2"));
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
