//! The lent-tool exchanges `yi acp` had with a client at 788d15d48, recorded on a faux-model run
//! (crates/types/tests/fixtures/acp/tools, cwd scrubbed), against the worker's own code.
use std::error::Error;

use serde_json::Value;
use yi_acp::client_tools::{read_answer, tool_call_request};
use yi_runtime::ClientAnswer;
use yi_types::acp::{AcpClientTool, AcpToolCallParams};
use yi_types::acp_method::AcpSessionParams;

type TestResult = Result<(), Box<dyn Error>>;

fn lines(name: &str) -> Result<Vec<(String, Value)>, Box<dyn Error>> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../types/tests/fixtures/acp/tools")
        .join(name);
    let text = std::fs::read_to_string(path)?;
    let parsed = text
        .lines()
        .map(|line| Ok((line.to_owned(), serde_json::from_str(line)?)));
    parsed
        .collect::<Result<_, serde_json::Error>>()
        .map_err(Into::into)
}

/// Dies with a declaration read differently than it was sent: a key renamed, a field the client
/// added dropped, or a limit refusal worded off what the binary wrote.
#[test]
fn each_recorded_declaration_reads_back_as_sent() -> TestResult {
    let recorded = lines("declare-v1.jsonl")?;
    let mut read = 0_usize;
    for pair in recorded.chunks(2) {
        let [(request, sent), (_, reply)] = pair else {
            return Err("a request without its reply".into());
        };
        let asked: AcpSessionParams = yi_acp::method::parse(&sent["params"]);
        let lent: Vec<AcpClientTool> = serde_json::from_value(asked.meta.yi.tools.clone())?;
        let tools = serde_json::to_string(&lent)?;
        assert!(request.contains(&format!("\"tools\":{tools}")), "{request}");
        if reply["error"]["message"] == "a lent tool's name is 65 bytes; CLIENT_TOOL_NAME_MAX is 64"
        {
            let refused = yi_runtime::check_lent(&lent).err();
            assert_eq!(refused.as_deref(), reply["error"]["message"].as_str());
        }
        read = read.saturating_add(1);
    }
    assert_eq!(read, 4, "every recorded declaration");
    Ok(())
}

/// Dies with the `_yi/tool_call` frame drifting from what the worker wrote, or a recorded reply
/// read as anything but the result the client sent.
#[test]
fn each_recorded_call_is_what_the_worker_writes_and_its_reply_reads_back() -> TestResult {
    let recorded = lines("call-v1.jsonl")?;
    for pair in recorded.chunks(2) {
        let [(request, asked), (reply, answered)] = pair else {
            return Err("a call without its reply".into());
        };
        let params: AcpToolCallParams = serde_json::from_value(asked["params"].clone())?;
        let id = asked["id"].as_str().ok_or("a call without an id")?;
        assert_eq!(
            serde_json::to_string(&tool_call_request(id, &params))?,
            *request
        );
        let ClientAnswer::Replied(result) = read_answer(Some(answered.clone()), false, false)
        else {
            return Err(format!("not read as a reply: {reply}").into());
        };
        let result = serde_json::to_string(&result)?;
        assert!(reply.contains(&format!("\"result\":{result}")), "{reply}");
    }
    Ok(())
}
