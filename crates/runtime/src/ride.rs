//! A work call names the todo it serves, so the list follows the calls and a tick is the call
//! that proved it.

use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use yi_loop::interrupt::InterruptSignal;
use yi_loop::tool::ToolFuture;
use yi_loop::{AgentTool, ToolOutcome};
use yi_types::message::Content;
use yi_types::model::ToolDef;
use yi_types::plan::doc::{Todo, TodoLabel, TodoState};
use yi_types::todo::TodoList;
use yi_types::todo_row::Placed;

use yi_types::message::AgentMessage;

use crate::todo::{Op, Target, TodoStore, done, id_needle, mirror, names};

pub const FIELD: &str = "todo";
const FIELD_HELP: &str =
    "the todo this call works on: `t2`, or `t2 done` when this call finishes it";
/// Incident: with the field on every tool a small model dropped `spec`'s own nested arguments
/// and looped until the run ended, so only the calls that change things carry it.
pub const WORK: &[&str] = &["bash", "edit", "write", "ipython"];
const ANSWER: &str = "answer";
const EVIDENCE_CHARS: usize = 160;

pub type Todos = Arc<dyn Fn() -> Option<Arc<TodoStore>> + Send + Sync>;
pub type Proof = Arc<Mutex<Option<(TodoLabel, String)>>>;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Label {
    pub needle: Option<String>,
    pub done: bool,
}

fn bare(word: &str) -> &str {
    word.trim_matches(|c| "\"`':.".contains(c))
}

/// Invariant: text after ` if ` or `evidence` is the model's own note and is never read, so a
/// tick rests on the call and not on what the model says the call showed.
pub fn parse(text: &str) -> Label {
    let head = text.split(" if ").next().unwrap_or_default();
    let head = head.split("evidence").next().unwrap_or_default();
    let mut label = Label::default();
    let mut rest: Vec<&str> = Vec::new();
    for word in head
        .split_whitespace()
        .map(bare)
        .filter(|word| !word.is_empty())
    {
        match word {
            "done" | "finished" | "complete" => label.done = true,
            "start" | "on" | "todo" => {}
            other => rest.push(other),
        }
    }
    if !rest.is_empty() {
        label.needle = Some(rest.join(" "));
    }
    label
}

/// Incident: commands that end `; echo "exit=$?"` exit 0 whatever happened, so a failing
/// status the command printed counts as a failure too.
fn printed_failure(output: &str) -> bool {
    output.lines().any(|line| {
        let line = line.trim().to_lowercase();
        ["exit=", "exit code: ", "exit code ", "exit: "]
            .iter()
            .any(|key| {
                line.find(key).is_some_and(|at| {
                    let tail = line.get(at.saturating_add(key.len())..).unwrap_or_default();
                    let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
                    digits.parse::<u32>().is_ok_and(|code| code != 0)
                })
            })
    })
}

fn landed(outcome: &ToolOutcome, output: &str) -> bool {
    let details = &outcome.result.details;
    let flag = |key: &str| details.get(key).and_then(Value::as_bool).unwrap_or(false);
    !yi_types::event::shown_failed(outcome.is_error, details)
        && !flag("timedOut")
        && !flag("cancelled")
        && !flag("backgrounded")
        && !printed_failure(output)
}

fn proof_of(args: &Map<String, Value>, output: &str) -> String {
    let clipped = |text: &str| -> String { text.chars().take(EVIDENCE_CHARS).collect() };
    let said = ["command", "path", "code"]
        .iter()
        .find_map(|key| args.get(*key).and_then(Value::as_str));
    let subject = said.unwrap_or_default().lines().next().unwrap_or_default();
    let last = output
        .lines()
        .rfind(|line| !line.trim().is_empty())
        .unwrap_or("ok");
    format!("`{}`: {}", clipped(subject), clipped(last.trim()))
}

/// The item and where it stands, which a reader of the row needs to draw the step without
/// the list.
fn placed(list: &TodoList, todo: &Todo) -> Placed {
    let at = list
        .items()
        .position(|item| item.id == todo.id)
        .unwrap_or(0);
    Placed {
        id: id_needle(todo).as_str().to_owned(),
        label: todo.label.as_str().to_owned(),
        at: at.saturating_add(1),
        of: list.items().count(),
    }
}

fn named(todo: &Todo) -> String {
    format!("{} {:?}", id_needle(todo).as_str(), todo.label.as_str())
}

/// The ids of the calls in `message` that named a todo: each one moved or confirmed the list.
pub fn labelled(message: &AgentMessage) -> Vec<&str> {
    let AgentMessage::Assistant { content, .. } = message else {
        return Vec::new();
    };
    let mut named = Vec::new();
    for block in content {
        if let Content::ToolCall { id, arguments, .. } = block
            && arguments.contains_key(FIELD)
        {
            named.push(id.as_str());
        }
    }
    named
}

fn is_running(todo: &Todo) -> bool {
    matches!(todo.state, TodoState::Running { .. })
}

/// Invariant: the drive row is the runtime's own and closes on its own evidence, so it never
/// makes a call owe a label.
fn is_open(todo: &Todo) -> bool {
    matches!(todo.state, TodoState::Running { .. } | TodoState::Pending) && !done::is_drive(todo)
}

fn open_names(list: &TodoList) -> String {
    let open: Vec<String> = list
        .items()
        .filter(|todo| is_open(todo))
        .map(named)
        .collect();
    open.join(" · ")
}

fn own(store: &TodoStore) -> Option<TodoList> {
    let list = store.list();
    mirror::plan_of(&list).is_none().then_some(list)
}

fn aimed<'a>(list: &'a TodoList, needle: Option<&str>) -> Option<&'a Todo> {
    match needle {
        Some(needle) => names::found(list, needle).map(|(_, todo)| todo),
        None => list.running(),
    }
}

fn tick(store: &TodoStore, todo: &Todo, evidence: String) -> Result<TodoList, String> {
    let done = Op::Done {
        target: Target::Label(id_needle(todo)),
        evidence: Some(evidence),
    };
    (store.apply(done, None))
        .map(|applied| applied.list)
        .map_err(|why| why.to_string())
}

pub struct Ride {
    inner: Arc<dyn AgentTool>,
    todos: Todos,
    proof: Proof,
}

impl Ride {
    pub fn wrap(inner: Arc<dyn AgentTool>, todos: Todos, proof: Proof) -> Arc<dyn AgentTool> {
        let carries = WORK.contains(&inner.name().as_ref()) || inner.name() == ANSWER;
        if !carries {
            return inner;
        }
        Arc::new(Self {
            inner,
            todos,
            proof,
        })
    }

    fn held(&self, todo: &Todo) -> Option<String> {
        self.proof.lock().ok().and_then(|slot| {
            slot.as_ref()
                .filter(|(id, _)| *id == id_needle(todo))
                .map(|(_, proof)| proof.clone())
        })
    }

    fn hold(&self, proof: Option<(TodoLabel, String)>) {
        if let Ok(mut slot) = self.proof.lock() {
            *slot = proof;
        }
    }

    /// What was closed, and the line of output it was closed on; `said` stands in where no
    /// call landed under the item, which is the answer closing the item it is.
    fn close(
        &self,
        store: &TodoStore,
        todo: &Todo,
        said: Option<String>,
    ) -> Option<(String, String)> {
        let proof = self.held(todo).or(said)?;
        let shown = proof
            .split_once("`: ")
            .map_or(proof.as_str(), |(_, line)| line);
        let shown = format!("proof: {shown}");
        tick(store, todo, proof).ok()?;
        self.hold(None);
        Some((format!("{} done", id_needle(todo).as_str()), shown))
    }

    fn before(&self, label: &Label, args: &Map<String, Value>) -> Vec<String> {
        let on_answer = label.done && self.inner.name() == ANSWER;
        let summary = args.get("summary").and_then(Value::as_str);
        let summary = summary.and_then(|text| text.lines().next());
        let said = || {
            let clipped: String = summary?.chars().take(EVIDENCE_CHARS).collect();
            on_answer.then(|| format!("`answer`: {clipped}"))
        };
        let Some(store) = (self.todos)() else {
            return Vec::new();
        };
        let Some(list) = own(&store) else {
            return Vec::new();
        };
        let ran = list.items().position(is_running);
        let Some(needle) = &label.needle else {
            let closed = (list.running().filter(|_| on_answer))
                .and_then(|todo| self.close(&store, todo, said()));
            return closed
                .map(|(closed, proof)| vec![closed, proof])
                .unwrap_or_default();
        };
        let Some((at, aimed)) = names::found(&list, needle) else {
            return vec![format!("no todo {needle:?}; open: {}", open_names(&list))];
        };
        // Incident: a small model ticked an item, named it again on its answer, and the label
        // started it afresh: the answer was held on a list it had just finished, three times.
        if aimed.state.is_terminal() {
            return Vec::new();
        }
        if is_running(aimed) {
            // Incident: an answer naming its own item done was held for that item being open.
            let closed = on_answer
                .then(|| self.close(&store, aimed, said()))
                .flatten();
            return closed
                .map(|(closed, proof)| vec![closed, proof])
                .unwrap_or_default();
        }
        let mut said = Vec::new();
        let earlier = ran
            .filter(|ran| *ran < at)
            .and_then(|ran| list.items().nth(ran));
        let closed = earlier.and_then(|todo| self.close(&store, todo, None));
        let (closed, proof) = closed.unzip();
        said.extend(closed);
        let started = own(&store).is_some_and(|now| now.items().nth(at).is_some_and(is_running));
        if !started {
            let start = Op::Start {
                label: id_needle(aimed),
                check: None,
            };
            if let Err(why) = store.apply(start, None) {
                said.push(format!("{} not started: {why}", id_needle(aimed).as_str()));
                return said;
            }
        }
        said.push(format!("now running: {}", placed(&list, aimed)));
        said.extend(proof);
        said
    }

    fn after(
        &self,
        label: &Label,
        args: &Map<String, Value>,
        outcome: &ToolOutcome,
        output: &str,
    ) -> Option<String> {
        if !label.done {
            return None;
        }
        if self.inner.name() == ANSWER {
            let store = (self.todos)()?;
            let list = own(&store)?;
            let aimed =
                aimed(&list, Some(label.needle.as_deref()?)).filter(|todo| is_running(todo))?;
            return Some(match self.close(&store, aimed, None) {
                Some((closed, proof)) => format!("{closed} · {proof}"),
                None => format!(
                    "{} still running: no landed call holds its proof",
                    id_needle(aimed).as_str()
                ),
            });
        }
        let store = (self.todos)()?;
        let list = own(&store)?;
        let aimed = aimed(&list, label.needle.as_deref());
        let Some(aimed) = aimed else {
            return Some("nothing ticked: no item is running".to_owned());
        };
        let id = id_needle(aimed);
        if !landed(outcome, output) {
            return Some(format!(
                "{} still running: this call did not succeed",
                id.as_str()
            ));
        }
        Some(match tick(&store, aimed, proof_of(args, output)) {
            Ok(list) => {
                self.hold(None);
                let next = list.running().map(|next| placed(&list, next));
                let then = next.map_or_else(
                    || "nothing left running".to_owned(),
                    |next| format!("next: {next}"),
                );
                format!("{} done by this call · {then}", id.as_str())
            }
            Err(why) => format!("{} not ticked: {why}", id.as_str()),
        })
    }
}

impl AgentTool for Ride {
    fn definition(&self) -> ToolDef {
        let mut def = self.inner.definition();
        let properties = def
            .parameters
            .get_mut("properties")
            .and_then(Value::as_object_mut);
        if let (None, Some(properties)) = (&def.freeform, properties) {
            properties.insert(
                FIELD.to_owned(),
                json!({"type": "string", "description": FIELD_HELP}),
            );
        }
        def
    }

    fn name(&self) -> std::borrow::Cow<'_, str> {
        self.inner.name()
    }

    /// Invariant: a call that names a todo runs in the order written, so its tick has one place.
    fn execution_mode(&self, args: &Map<String, Value>) -> yi_loop::config::ExecutionMode {
        if args.contains_key(FIELD) {
            return yi_loop::config::ExecutionMode::Sequential;
        }
        self.inner.execution_mode(args)
    }

    fn gates_message(&self, args: &Map<String, Value>) -> bool {
        self.inner.gates_message(args)
    }

    fn validate(&self, args: &Map<String, Value>) -> Result<(), String> {
        let mut args = args.clone();
        let said = args.remove(FIELD);
        let named = said
            .as_ref()
            .and_then(Value::as_str)
            .is_some_and(|text| !text.trim().is_empty());
        let open = || {
            let list = (self.todos)().and_then(|store| own(&store))?;
            list.items().any(is_open).then(|| open_names(&list))
        };
        if !named
            && WORK.contains(&self.inner.name().as_ref())
            && let Some(open) = open()
        {
            return Err(format!(
                "say which todo this call works on: add todo=\"<id>\", or \"<id> done\" when this call finishes it. Open: {open}"
            ));
        }
        self.inner.validate(&args)
    }

    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        mut args: Map<String, Value>,
        signal: &'a InterruptSignal,
    ) -> ToolFuture<'a> {
        let label = (args.remove(FIELD).as_ref().and_then(Value::as_str)).map(parse);
        Box::pin(async move {
            let kept = args.clone();
            let mut said = label
                .as_ref()
                .map_or_else(Vec::new, |label| self.before(label, &kept));
            let mut outcome = self.inner.execute(tool_call_id, args, signal).await;
            let output = yi_types::message::join_text(&outcome.result.content, "\n");
            if self.inner.name() != ANSWER && landed(&outcome, &output) {
                let target = label.as_ref().and_then(|label| {
                    let store = (self.todos)()?;
                    let list = own(&store)?;
                    aimed(&list, label.needle.as_deref())
                        .filter(|todo| is_running(todo))
                        .map(id_needle)
                });
                self.hold(target.map(|id| (id, proof_of(&kept, &output))));
            }
            said.extend(
                label
                    .as_ref()
                    .and_then(|label| self.after(label, &kept, &outcome, &output)),
            );
            // Invariant: the proof is the row's last part, since a line of output may hold any text.
            said.sort_by_key(|part| part.starts_with("proof: "));
            if !said.is_empty() {
                crate::affordance::append(
                    &mut outcome.result,
                    &format!("{}{}]", yi_types::todo_row::OPEN, said.join(" · ")),
                );
            }
            outcome
        })
    }

    fn execute_program<'a>(
        &'a self,
        tool_call_id: &'a str,
        mut args: Map<String, Value>,
        signal: &'a InterruptSignal,
    ) -> yi_loop::ProgramFuture<'a> {
        args.remove(FIELD);
        self.inner.execute_program(tool_call_id, args, signal)
    }
}
