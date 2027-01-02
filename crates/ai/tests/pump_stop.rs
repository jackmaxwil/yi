use std::error::Error;
use std::io::{BufReader, Read, Write};
use std::sync::mpsc;
use std::time::Duration;

use yi_ai::request::pump_sse;
use yi_loop::interrupt::InterruptSignal;
use yi_types::event::AssistantMessageEvent;
use yi_types::model::{LlmContext, Model};

/// Kimi's live chat stream for a bash call, 91 events, recorded on 2026-10-24.
const RECORDED: &str = include_str!("fixtures/kimi-chat-2026-10-24-bash.sse");

#[test]
fn an_abort_stops_the_provider_pump_at_the_next_event() -> Result<(), Box<dyn Error>> {
    let signal = InterruptSignal::default();
    let response = ureq::Response::new(200, "OK", RECORDED)?;
    let mut read = 0;
    pump_sse(response, Some(&signal.cut_flag()), |_| {
        read += 1;
        if read == 3 {
            signal.fire();
            // The next prompt opens a request while this pump is still blocked on its read.
            signal.clear_cut();
        }
        Ok(true)
    })?;
    assert_eq!(
        read, 3,
        "the pump read {read} events after an abort at the third"
    );
    Ok(())
}

/// Where the provider goes silent, with the connection left open.
#[derive(Clone, Copy, Debug)]
enum Silent {
    BeforeHeaders,
    MidStream,
    OnAReusedSocket,
}

enum Heard {
    Waiting,
    Closed(bool),
}

const HEAD: &str = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n";

/// Takes one connection, says when its request waits on the silence, then whether it was closed.
fn silent(at: Silent) -> std::io::Result<(u16, mpsc::Receiver<Heard>)> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let (tell, heard) = mpsc::channel();
    crate::threads::spawn(move || -> std::io::Result<()> {
        let (stream, _) = listener.accept()?;
        let mut stream = BufReader::new(stream);
        crate::loopback::read_request(&mut stream);
        match at {
            Silent::BeforeHeaders => {}
            Silent::MidStream => write!(stream.get_mut(), "{HEAD}\r\n: hello\n\n")?,
            Silent::OnAReusedSocket => {
                write!(stream.get_mut(), "{HEAD}content-length: 0\r\n\r\n")?;
                crate::loopback::read_request(&mut stream);
            }
        }
        let _ = tell.send(Heard::Waiting);
        (stream.get_ref()).set_read_timeout(Some(Duration::from_secs(20)))?;
        // A close over unread bytes is a reset, and only a read that ran out of time found it open.
        let closed = match stream.read(&mut [0; 1]) {
            Ok(read) => read == 0,
            Err(error) => error.kind() == std::io::ErrorKind::ConnectionReset,
        };
        let _ = tell.send(Heard::Closed(closed));
        Ok(())
    });
    Ok((port, heard))
}

type Events = tokio::sync::mpsc::Receiver<AssistantMessageEvent>;

fn ask(api: &str, model: &Model, signal: &InterruptSignal) -> Events {
    let context = LlmContext {
        cache_ttl: yi_types::model::Ttl::Min5,
        cache_tail: true,
        system_prompt: String::new(),
        messages: Vec::new(),
        transient: Vec::new(),
        schema: None,
        shared_through: None,
        reuse: yi_types::model::Reuse::Loop,
        tools: None,
        tool_choice: None,
    };
    let stop = Some(signal.cut_flag());
    let anthropic = yi_ai::anthropic::AnthropicOptions {
        stop: stop.clone(),
        ..Default::default()
    };
    let openai = yi_ai::openai::OpenAiOptions {
        stop,
        ..Default::default()
    };
    match api {
        "anthropic" => yi_ai::anthropic::stream(model, &context, &anthropic, "k"),
        "chat" => yi_ai::openai::stream(model, &context, &openai, "k"),
        _ => yi_ai::openai_responses::stream(model, &context, &openai, "k"),
    }
}

/// Runs a request into `at`'s silence, ends it with `end`, and fails unless the socket closed.
fn closes(at: Silent, end: impl Fn(&InterruptSignal, Events)) -> Result<(), Box<dyn Error>> {
    let runtime = tokio::runtime::Builder::new_current_thread().build()?;
    let _entered = runtime.enter();
    for api in ["anthropic", "chat", "responses"] {
        let (port, heard) = silent(at)?;
        let url = format!("http://127.0.0.1:{port}");
        let model = crate::common::model("m", "openai-chat", "p", &url, None);
        let signal = InterruptSignal::default();
        if let Silent::OnAReusedSocket = at {
            let mut first = ask(api, &model, &signal);
            while first.blocking_recv().is_some() {}
        }
        let events = ask(api, &model, &signal);
        let patience = Duration::from_secs(10);
        assert!(matches!(heard.recv_timeout(patience)?, Heard::Waiting));
        end(&signal, events);
        let closed = heard.recv_timeout(patience);
        assert!(
            matches!(closed, Ok(Heard::Closed(true))),
            "{api}, silent {at:?}: the connection stayed open and billed"
        );
    }
    Ok(())
}

/// Dies with an Esc that only a later event could carry out: a silent provider held the
/// connection, and billed it, until the model's read limit of 900 s.
#[test]
fn an_abort_closes_a_provider_connection_that_says_nothing() -> Result<(), Box<dyn Error>> {
    for at in [
        Silent::BeforeHeaders,
        Silent::MidStream,
        Silent::OnAReusedSocket,
    ] {
        closes(at, |signal, mut events| {
            signal.fire();
            while events.blocking_recv().is_some() {}
        })?;
    }
    Ok(())
}

/// Dies with a request that runs on after its reader went: nobody reads what it is billed for.
#[test]
fn a_dropped_reader_closes_its_provider_connection() -> Result<(), Box<dyn Error>> {
    closes(Silent::BeforeHeaders, |_, events| drop(events))?;
    closes(Silent::MidStream, |_, events| drop(events))
}
