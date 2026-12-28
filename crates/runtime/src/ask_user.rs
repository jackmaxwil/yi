use std::sync::Arc;

use serde_json::{Map, Value};

#[derive(Default)]
pub struct AskUserTool {
    parent: Option<crate::mailbox::ParentLink>,
    unattended: bool,
    broker: Option<Arc<crate::permission::PermissionBroker>>,
    timer: Option<Timer>,
}

/// How long a question with a recommended option waits before the session goes on with it.
#[derive(Clone)]
pub struct Timer {
    pub wait: std::time::Duration,
    /// How many messages the person has typed, so an answer is seen whatever it says.
    pub typed: Arc<dyn Fn() -> usize + Send + Sync>,
    /// Wakes the session with a note.
    pub wake: Arc<dyn Fn(String) + Send + Sync>,
}

const DEFAULT_WAIT_SECS: u64 = 300;

impl Timer {
    fn of(session: &crate::AgentSession, home: &std::path::Path) -> Option<Self> {
        let set = crate::settings::user_config(home).and_then(|config| config.ask);
        let secs = set
            .and_then(|ask| ask.wait_secs)
            .unwrap_or(DEFAULT_WAIT_SECS);
        let (store, wake) = (session.store_handle(), session.heartbeat_hook());
        (secs > 0).then(|| Self {
            wait: std::time::Duration::from_secs(secs),
            typed: Arc::new(move || {
                store().map_or(0, |store| {
                    let session = yi_session::lock_session(&store);
                    session.entries().filter(|entry| typed(entry)).count()
                })
            }),
            wake: Arc::new(move |note| {
                let note = crate::session::host_text(yi_types::message::HostSource::Notice, &note);
                wake(note, yi_types::schedule::DeliveryMode::Steer);
            }),
        })
    }

    /// Goes on with `label` unless the person types first; an unlabelled question never gets here.
    fn start(&self, question: &str, label: &str, why: &str) {
        let Ok(reactor) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (timer, before) = (self.clone(), (self.typed)());
        let note = format!(
            "No answer in {} s to \"{question}\". Go on with the option you recommended, {label} ({why}), and record in the report that you chose it because nobody answered.",
            self.wait.as_secs()
        );
        reactor.spawn(async move {
            tokio::time::sleep(timer.wait).await;
            if (timer.typed)() == before {
                (timer.wake)(note);
            }
        });
    }
}

fn typed(entry: &yi_types::entry::Entry) -> bool {
    use yi_types::message::AgentMessage;
    matches!(entry, yi_types::entry::Entry::Message {
        message: AgentMessage::User { attribution, timestamp, .. }, ..
    } if attribution.reads_as_typed(*timestamp))
}

impl AskUserTool {
    pub fn asking(mut self, parent: Option<crate::mailbox::ParentLink>) -> Self {
        self.parent = parent;
        self
    }

    pub fn unattended(mut self, unattended: bool) -> Self {
        self.unattended = unattended;
        self
    }

    pub fn with_broker(mut self, broker: Option<Arc<crate::permission::PermissionBroker>>) -> Self {
        self.broker = broker;
        self
    }

    pub fn with_timer(mut self, timer: Option<Timer>) -> Self {
        self.timer = timer;
        self
    }
}

/// One `ask_user` option as the result text and the question card both read it.
pub struct AskOption<'a> {
    pub label: &'a str,
    pub description: Option<&'a str>,
    pub preview: Option<&'a str>,
    /// Why the asker would pick this one: a reason is what makes it a recommendation.
    pub recommended: Option<&'a str>,
}

/// The one option with a reason to pick it. Two are no recommendation, and neither is coming first.
pub fn recommended<'a, 'b>(options: &'b [AskOption<'a>]) -> Option<(&'b AskOption<'a>, &'a str)> {
    let mut named = options
        .iter()
        .filter_map(|option| Some((option, option.recommended?)));
    named.next().filter(|_| named.next().is_none())
}

/// Invariant: the one reader of `options`, so the number the model is shown and the key the
/// person presses name the same option; an entry with no label is dropped from both.
pub fn ask_options(options: Option<&Value>) -> Vec<AskOption<'_>> {
    fn text<'a>(option: &'a Value, key: &str) -> Option<&'a str> {
        let text = option.get(key)?.as_str()?.trim();
        (!text.is_empty()).then_some(text)
    }
    let options = options.and_then(Value::as_array).into_iter().flatten();
    options
        .filter_map(|option| {
            let label = match option {
                Value::String(label) => Some(label.trim()).filter(|label| !label.is_empty()),
                _ => text(option, "label"),
            }?;
            let preview = option.get("preview").and_then(Value::as_str);
            Some(AskOption {
                label,
                description: text(option, "description"),
                preview: preview
                    .filter(|preview| !preview.trim().is_empty())
                    .map(str::trim_end),
                recommended: text(option, "recommended"),
            })
        })
        .collect()
}

fn question_text(input: &Map<String, Value>) -> Option<String> {
    let question = input.get("question").and_then(Value::as_str)?.trim();
    if question.is_empty() {
        return None;
    }
    let mut text = question.to_owned();
    for (index, option) in ask_options(input.get("options")).iter().enumerate() {
        let number = index.saturating_add(1);
        match option.description {
            Some(description) => {
                text.push_str(&format!("\n  {number}. {}: {description}", option.label));
            }
            None => text.push_str(&format!("\n  {number}. {}", option.label)),
        }
    }
    if let Some((option, why)) = recommended(&ask_options(input.get("options"))) {
        text.push_str(&format!("\nRecommended: {}, because {why}", option.label));
    }
    Some(text)
}

const SCHEMA: &str = r#"{"type":"object","properties":{"question":{"type":"string","description":"What only the user can decide, in one sentence"},"options":{"type":"array","items":{"type":"object","properties":{"label":{"type":"string"},"description":{"type":"string","description":"One line: what it costs or buys"},"preview":{"type":"string","description":"A mock, snippet or prose, five lines"},"recommended":{"type":"string","description":"On one option at most: why you would pick it, from what you read or ran"}},"required":["label"]},"description":"Two to four choices"}}}"#;

pub const ASK_USER_GUIDE: &str = "Ask the user something only they can decide, and end the turn on it. Pass `question` with two to four `options`; never write a multiple-choice question as prose. First finish the work that does not wait on the answer, and block the todo that does.\n\nGive one option `recommended` when what you read or ran supports it, and say why in that field. If the user does not answer in time, or nobody can be reached, you go on with it and record that you did. With no such reason mark none: the question then waits for its answer. Never ask this way to waive one of the repository's rules or its check, or to do what cannot be undone: that takes the user's own yes.\n\nIn design talk (brainstorm, change plan, architecture, targets, a choice between looks) ask more: read first, then put up to four questions in one turn, one call each, in plain words. Each option is {label, description}: a few words, then one line on what it costs or buys. When options differ in how they look or run, add a `preview` (a mock, snippet or prose; five lines show). A skip means go with the option you recommended, else your best reading, and say so.";

pub(crate) fn schema() -> Value {
    serde_json::from_str(SCHEMA).unwrap_or_default()
}

impl yi_tools::Tool for AskUserTool {
    fn name(&self) -> &str {
        "ask_user"
    }

    fn description(&self) -> &str {
        if self.parent.is_some() {
            return "Ask your parent something only it can decide; the call waits for its answer and returns it. Pass `question` with two to four `options`, one `recommended` and why; never write a multiple-choice question as prose.";
        }
        "Ask the user a question only they can decide, with two to four `options`, not as prose; ends the turn. Guide: read(\"yi://tools/ask_user\")."
    }

    fn schema(&self) -> Value {
        schema()
    }

    fn table_schema(&self) -> Value {
        yi_tools::shape_only(&self.schema())
    }

    fn kind(&self) -> yi_tools::ToolKind {
        yi_tools::ToolKind::Read
    }

    fn rests_on_earlier(&self) -> bool {
        true
    }

    fn validate(&self, input: &Map<String, Value>) -> Result<(), String> {
        question_text(input)
            .map(|_| ())
            .ok_or_else(|| "ask_user needs a `question`".to_owned())
    }

    fn execute(
        &self,
        input: Map<String, Value>,
        context: &yi_tools::ToolContext,
    ) -> yi_tools::ToolOutput {
        let Some(text) = question_text(&input) else {
            return yi_tools::error_output("ask_user needs a `question`");
        };
        let options = ask_options(input.get("options"));
        let chosen = recommended(&options);
        let free = self.unattended
            || self
                .broker
                .as_ref()
                .is_some_and(|broker| broker.unattended());
        if free {
            return yi_tools::text_output(match chosen {
                Some((option, why)) => format!(
                    "Nobody can be reached to answer: {text}\nGo on with {} ({why}), and record in the report that you chose it unasked.",
                    option.label
                ),
                None => format!(
                    "Nobody can be reached to answer: {text}\nNo option is recommended, so leave it undecided: finish what does not depend on it, and say in the report what is undecided and why."
                ),
            });
        }
        if let Some(parent) = &self.parent {
            return match parent.ask(&text, &context.cancelled) {
                Ok(answer) => {
                    let mut output =
                        yi_tools::text_output(format!("Your parent answered: {answer}"));
                    let value = yi_types::tool_value::AnswerValue { answer };
                    output.value = (context.program)
                        .then(|| serde_json::to_value(value).unwrap_or(Value::Null));
                    output
                }
                Err(refusal) => yi_tools::error_output(refusal),
            };
        }
        let waits = match (chosen, &self.timer) {
            (Some((option, why)), Some(timer)) => {
                timer.start(&text, option.label, why);
                let secs = timer.wait.as_secs();
                format!(
                    " After {secs} s with none, you go on with {}.",
                    option.label
                )
            }
            _ => String::new(),
        };
        let mut output = yi_tools::text_output(format!(
            "Question for the user: {text}\nThe turn ends here; the user's next message is the answer.{waits}"
        ));
        output.result.terminate = Some(true);
        output
    }
}

pub fn wire(
    session: &crate::AgentSession,
    wiring: &crate::wiring::RuntimeWiring,
    tools: &mut Vec<Arc<dyn yi_tools::Tool>>,
) {
    let parent = wiring.parent_link.clone();
    let unattended = parent.is_none()
        && wiring
            .broker
            .as_ref()
            .is_some_and(|broker| broker.unattended());
    let timer = (parent.is_none() && !unattended).then(|| Timer::of(session, &wiring.home));
    let ask = AskUserTool::default()
        .with_timer(timer.flatten())
        .asking(parent)
        .unattended(unattended)
        .with_broker(wiring.broker.clone());
    tools.push(Arc::new(ask));
}
