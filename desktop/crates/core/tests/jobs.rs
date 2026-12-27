use serde_json::json;
use yd_core::ids::Millis;
use yd_core::reduce::turns::{Body, CallId, Message, ToolCall, ToolState, Transcript};
use yi_types::message::{AgentMessage, Content, HostSource};

fn starter(id: &str, command: &str, at: u64) -> ToolCall {
    ToolCall {
        id: CallId::new(id),
        name: "bash".to_owned(),
        args: json!({"command": command}),
        state: ToolState::Done,
        details: json!({"job": 1, "backgrounded": true}),
        started: Some(Millis(at)),
        ..ToolCall::default()
    }
}

fn arrival(at: u64, text: &str) -> Message {
    Message {
        entry: None,
        at: Millis(at),
        done: Some(Millis(at)),
        body: Body::Message(Box::new(AgentMessage::host_text(HostSource::Job, text, at))),
        thoughts: std::collections::BTreeMap::new(),
    }
}

#[test]
fn a_result_does_not_take_an_older_jobs_command() -> Result<(), Box<dyn std::error::Error>> {
    let mut transcript = Transcript::default();
    let old = starter("old", "make\nold script", 10);
    transcript.tools.insert(old.id.clone(), old);
    let wait = ToolCall {
        name: "bash".to_owned(),
        args: json!({"job": 1}),
        state: ToolState::Done,
        output: vec![Content::Text {
            text: "job 1 finished (exit 0): gmake\nbuilt".to_owned(),
            text_signature: None,
        }],
        details: json!({"job": 1, "exitCode": 0}),
        started: Some(Millis(20)),
        ..ToolCall::default()
    };
    assert_eq!(
        transcript.job_call(&wait).ok_or("no wait card")?.command,
        "gmake"
    );
    let result = arrival(
        20,
        "<async_result job=\"1\">job 1 finished (exit 0): gmake\nbuilt</async_result>",
    );
    let (card, output) = transcript.arrival(&result).ok_or("no arrival card")?;
    assert_eq!(card.command, "gmake");
    assert_eq!(output, "built");
    Ok(())
}

#[test]
fn an_arrival_uses_the_starter_before_it_not_a_later_reused_number()
-> Result<(), Box<dyn std::error::Error>> {
    let mut transcript = Transcript::default();
    for call in [
        starter("old", "make\nold script", 10),
        starter("new", "make\nnew script", 30),
    ] {
        transcript.tools.insert(call.id.clone(), call);
    }
    let result = arrival(
        20,
        "<async_result job=\"1\">job 1 finished (exit 0): make\nold script\nbuilt</async_result>",
    );
    let (card, output) = transcript.arrival(&result).ok_or("no arrival card")?;
    assert_eq!(card.command, "make old script");
    assert_eq!(output, "built");
    Ok(())
}
