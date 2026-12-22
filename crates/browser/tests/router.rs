use serde_json::Value;
use yi_browser::{Router, Update};
use yi_types::cdp::CdpMessage;

const FIRST: &str = "data:text/html,<body style='margin:0;background:%23c33'><a href=x>first</a>";
const SECOND: &str = "data:text/html,<body style='margin:0;background:%233c3'>second</body>";

fn fixture(name: &str) -> Result<Vec<u8>, std::io::Error> {
    let current = std::env::current_dir()?;
    let root = current
        .ancestors()
        .find(|path| path.join("crates/types").is_dir())
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "workspace root"))?;
    std::fs::read(root.join("crates/types/tests/fixtures").join(name))
}

fn sent(router: &mut Router) -> Result<Vec<Value>, serde_json::Error> {
    router.take().iter().map(serde_json::to_value).collect()
}

/// The transcript is Chrome's own pipe output, recorded while a client sent the commands in
/// the sent file; replayed through the router, the router must send exactly those commands.
#[test]
fn a_recorded_pipe_replays_into_the_commands_chrome_answered()
-> Result<(), Box<dyn std::error::Error>> {
    let transcript = fixture("cdp-pipe-v1.bin")?;
    let expected: Vec<Value> = serde_json::from_slice(&fixture("cdp-pipe-v1-sent.json")?)?;
    let mut router = Router::new(FIRST, (64, 48), 1);
    let mut commands = sent(&mut router)?;
    let mut updates = Vec::new();
    for frame in transcript
        .split(|byte| *byte == 0)
        .filter(|frame| !frame.is_empty())
    {
        let message: CdpMessage = serde_json::from_slice(frame)?;
        let update = router.feed(message);
        let first_frame = matches!(update, Some(Update::Frame(_)))
            && !updates.iter().any(|u| matches!(u, Update::Frame(_)));
        updates.extend(update);
        if first_frame {
            commands.extend(sent(&mut router)?);
            router.navigate(SECOND);
        }
        commands.extend(sent(&mut router)?);
    }
    assert_eq!(commands, expected);
    let shapes: Vec<&str> = updates
        .iter()
        .map(|update| match update {
            Update::Frame(png) if png.starts_with("iVBORw0KGgo") => "png",
            Update::Frame(_) => "frame that is not a PNG",
            Update::Url(url) if url == SECOND => "second",
            Update::Url(_) => "another url",
            Update::NavigateFailed(_) => "navigate failed",
            Update::Skipped(_) => "skipped",
            Update::Failed(_) => "failed",
            Update::PageError(_) => "page error",
            Update::Answer(..) => "answer",
        })
        .collect();
    assert_eq!(shapes, ["png", "second", "png"]);
    Ok(())
}

#[test]
fn an_error_answer_names_its_method_and_a_stray_id_is_ignored()
-> Result<(), Box<dyn std::error::Error>> {
    let mut router = Router::new("about:blank", (10, 10), 1);
    router.take();
    let stray: CdpMessage = serde_json::from_str(r#"{"id": 99, "result": {}}"#)?;
    assert_eq!(router.feed(stray), None);
    let refused: CdpMessage =
        serde_json::from_str(r#"{"id": 1, "error": {"code": -32000, "message": "no target"}}"#)?;
    assert_eq!(
        router.feed(refused),
        Some(Update::Failed("Target.createTarget: no target".to_owned()))
    );
    Ok(())
}

/// Input typed while Chrome is still attaching would reach it with no session and be refused,
/// failing the pane; it is dropped until the page session exists.
#[test]
fn input_before_the_page_session_sends_nothing() -> Result<(), Box<dyn std::error::Error>> {
    let mut router = Router::new("about:blank", (10, 10), 1);
    router.take();
    router.insert_text("a");
    router.reload();
    assert!(sent(&mut router)?.is_empty());
    Ok(())
}

/// At scale 2 the viewport is in CSS pixels with a device scale factor of 2, and the screencast
/// asks for the device size, so the frame is sharp rather than stretched.
#[test]
fn a_scaled_viewport_asks_for_device_sized_frames() -> Result<(), Box<dyn std::error::Error>> {
    let mut router = Router::new("about:blank", (32, 24), 2);
    router.take();
    router.feed(serde_json::from_str(
        r#"{"id": 1, "result": {"targetId": "T"}}"#,
    )?);
    router.feed(serde_json::from_str(
        r#"{"id": 2, "result": {"sessionId": "S"}}"#,
    )?);
    let params = |commands: &[Value], method: &str| {
        commands
            .iter()
            .find(|command| command["method"] == method)
            .map(|command| command["params"].clone())
    };
    let commands = sent(&mut router)?;
    let metrics = params(&commands, "Emulation.setDeviceMetricsOverride").ok_or("no metrics")?;
    assert_eq!(metrics["width"], 32);
    assert_eq!(metrics["deviceScaleFactor"], 2);
    let cast = params(&commands, "Page.startScreencast").ok_or("no screencast")?;
    assert_eq!(
        (&cast["maxWidth"], &cast["maxHeight"]),
        (&64.into(), &48.into())
    );
    Ok(())
}

/// Dies with a page on a phone drawn as a desktop's, one left with the soft frame, or one whose
/// engine will not draw a still taken for dead.
#[test]
fn a_phones_page_says_so_and_a_still_is_one_more_frame() -> Result<(), Box<dyn std::error::Error>> {
    let mut router = Router::new("about:blank", (402, 570), 3);
    router.phone();
    router.take();
    router.feed(serde_json::from_str(
        r#"{"id": 1, "result": {"targetId": "T"}}"#,
    )?);
    router.feed(serde_json::from_str(
        r#"{"id": 2, "result": {"sessionId": "S"}}"#,
    )?);
    let commands = sent(&mut router)?;
    let params = |method: &str| {
        let found = commands.iter().find(|command| command["method"] == method);
        found.map_or(Value::Null, |command| command["params"].clone())
    };
    let agent = params("Emulation.setUserAgentOverride")["userAgent"].clone();
    assert!(agent.as_str().is_some_and(|agent| agent.contains("iPhone")));
    assert_eq!(
        params("Emulation.setTouchEmulationEnabled")["enabled"],
        true
    );
    let metrics = params("Emulation.setDeviceMetricsOverride");
    assert_eq!(
        (&metrics["width"], &metrics["screenWidth"]),
        (&402.into(), &402.into())
    );

    router.still();
    let still = sent(&mut router)?;
    assert_eq!(still[0]["method"], "Page.captureScreenshot");
    let drawn = router.feed(answer(
        &still[0]["id"],
        serde_json::json!({"data": "cGFnZQ=="}),
    )?);
    assert!(matches!(drawn, Some(Update::Frame(data)) if data == "cGFnZQ=="));
    router.still();
    let refused = serde_json::json!({
        "id": sent(&mut router)?[0]["id"], "error": {"code": -32000, "message": "no"},
    });
    let refused = router.feed(serde_json::from_value(refused)?);
    assert!(refused.is_none(), "the soft frame stays: {refused:?}");
    router.freeze();
    sent(&mut router)?;
    router.still();
    assert!(
        sent(&mut router)?.is_empty(),
        "a frozen page keeps its picture"
    );
    Ok(())
}

/// A bad URL is a page outcome, not a dead browser.
#[test]
fn a_navigation_error_is_not_a_failure() -> Result<(), Box<dyn std::error::Error>> {
    let mut router = Router::new("about:blank", (10, 10), 1);
    router.take();
    let target: CdpMessage = serde_json::from_str(r#"{"id": 1, "result": {"targetId": "T"}}"#)?;
    router.feed(target);
    let attach: CdpMessage = serde_json::from_str(r#"{"id": 2, "result": {"sessionId": "S"}}"#)?;
    router.feed(attach);
    router.take();
    router.navigate("http://nope.invalid/");
    let id = sent(&mut router)?
        .first()
        .and_then(|command| command.get("id")?.as_u64())
        .ok_or("a navigate command")?;
    let answer: CdpMessage = serde_json::from_str(&format!(
        r#"{{"id": {id}, "result": {{"errorText": "net::ERR_NAME_NOT_RESOLVED"}}}}"#
    ))?;
    assert_eq!(
        router.feed(answer),
        Some(Update::NavigateFailed(
            "net::ERR_NAME_NOT_RESOLVED".to_owned()
        ))
    );
    Ok(())
}

/// The navigate goes out after the attach: before it page commands are dropped, and the error
/// would answer `Target.createTarget` instead.
#[test]
fn an_error_object_answering_a_navigation_is_a_page_outcome()
-> Result<(), Box<dyn std::error::Error>> {
    let mut router = Router::new("about:blank", (10, 10), 1);
    router.take();
    router.feed(serde_json::from_str(
        r#"{"id": 1, "result": {"targetId": "T"}}"#,
    )?);
    router.feed(serde_json::from_str(
        r#"{"id": 2, "result": {"sessionId": "S"}}"#,
    )?);
    router.take();
    router.navigate("http://my server");
    let commands = router.take();
    let navigate = commands.last().ok_or("no navigate command was queued")?;
    assert_eq!(navigate.method, "Page.navigate");
    let refused: CdpMessage = serde_json::from_str(&format!(
        r#"{{"id": {}, "error": {{"code": -32602, "message": "Cannot navigate to invalid URL"}}}}"#,
        navigate.id
    ))?;
    assert_eq!(
        router.feed(refused),
        Some(Update::NavigateFailed(
            "Cannot navigate to invalid URL".to_owned()
        ))
    );
    Ok(())
}

fn attached(router: &mut Router) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    router.take();
    router.feed(serde_json::from_str(
        r#"{"id": 1, "result": {"targetId": "T"}}"#,
    )?);
    router.feed(serde_json::from_str(
        r#"{"id": 2, "result": {"sessionId": "S"}}"#,
    )?);
    Ok(sent(router)?)
}

/// Dies with Moli's uncaught errors lost: it never sends `Runtime.exceptionThrown`, so a
/// watching router must install the listener before the page runs and read its console line.
/// The console line is the one Moli 1.1.28 sent for `undefinedFunction()` on a served page.
#[test]
fn a_watching_router_installs_the_listener_and_reports_the_error_it_logs()
-> Result<(), Box<dyn std::error::Error>> {
    let mut plain = Router::new("about:blank", (10, 10), 1);
    let methods = |commands: &[Value]| -> Vec<String> {
        commands
            .iter()
            .filter_map(|c| c["method"].as_str().map(str::to_owned))
            .collect()
    };
    assert!(!methods(&attached(&mut plain)?).contains(&"Runtime.enable".to_owned()));
    let mut router = Router::new("about:blank", (10, 10), 1);
    router.watch();
    let commands = attached(&mut router)?;
    let named = methods(&commands);
    let install = named
        .iter()
        .position(|m| m == "Page.addScriptToEvaluateOnNewDocument")
        .ok_or("no listener installed")?;
    let cast = named
        .iter()
        .position(|m| m == "Page.startScreencast")
        .ok_or("no cast")?;
    assert!(install < cast, "{named:?}");
    let logged: yi_types::cdp::CdpMessage = serde_json::from_str(
        r#"{"method": "Runtime.consoleAPICalled", "sessionId": "S", "params": {"type": "error",
        "args": [{"type": "string", "value": "uncaught: Uncaught ReferenceError: undefinedFunction is not defined"}]}}"#,
    )?;
    assert_eq!(
        router.feed(logged),
        Some(Update::PageError(
            "uncaught: Uncaught ReferenceError: undefinedFunction is not defined".to_owned()
        ))
    );
    let info: yi_types::cdp::CdpMessage = serde_json::from_str(
        r#"{"method": "Runtime.consoleAPICalled", "params": {"type": "log", "args": [{"value": "hi"}]}}"#,
    )?;
    assert_eq!(router.feed(info), None, "a plain log is not an error");
    Ok(())
}

/// Dies with a frozen page still streaming, or a thawed one never restarting its screencast.
#[test]
fn a_frozen_page_stops_its_screencast_until_thawed() -> Result<(), Box<dyn std::error::Error>> {
    let mut router = Router::new("about:blank", (10, 10), 1);
    attached(&mut router)?;
    router.freeze();
    let stopped = sent(&mut router)?;
    assert_eq!(stopped.len(), 1);
    assert_eq!(stopped[0]["method"], "Page.stopScreencast");
    router.resize((20, 20), 1);
    let resized = sent(&mut router)?;
    assert!(
        !resized
            .iter()
            .any(|c| c["method"] == "Page.startScreencast"),
        "a frozen page restarted on resize: {resized:?}"
    );
    router.thaw();
    assert!(
        sent(&mut router)?
            .iter()
            .any(|c| c["method"] == "Page.startScreencast")
    );
    Ok(())
}

/// Dies with a photograph page's next view still sent as JPEG, or with the screencast started
/// twice for one page view: a view starts as PNG, in the one restart the navigation makes.
#[test]
fn a_lossy_screencast_is_jpeg_until_the_next_page_view() -> Result<(), Box<dyn std::error::Error>> {
    let mut router = Router::new("about:blank", (10, 10), 1);
    attached(&mut router)?;
    let starts = |router: &mut Router| -> Result<Vec<Value>, serde_json::Error> {
        let calls = sent(router)?.into_iter();
        Ok(calls
            .filter(|call| call["method"] == "Page.startScreencast")
            .map(|call| call["params"]["format"].clone())
            .collect())
    };
    router.lossy();
    router.lossy();
    assert_eq!(starts(&mut router)?, ["jpeg"], "one start for one change");
    router.feed(serde_json::from_str(
        r#"{"method": "Page.frameNavigated", "sessionId": "S", "params": {"frame": {"id": "F", "url": "https://example.com/"}}}"#,
    )?);
    assert_eq!(starts(&mut router)?, ["png"], "one start for the page view");
    Ok(())
}

fn answer(id: &Value, result: Value) -> Result<CdpMessage, serde_json::Error> {
    serde_json::from_value(serde_json::json!({"id": id, "result": result}))
}

/// Dies with a gated page sent somewhere before the engine has said it pauses requests, or
/// loading at all on an engine that refuses to: the first requests would leave unjudged.
#[test]
fn a_gated_page_is_ready_only_once_the_engine_pauses_requests()
-> Result<(), Box<dyn std::error::Error>> {
    let attached = |gated: bool| -> Result<(Router, Vec<Value>), Box<dyn std::error::Error>> {
        let mut router = Router::new(FIRST, (64, 48), 1);
        if gated {
            router.gate();
        }
        let target = sent(&mut router)?;
        let id = target
            .first()
            .map(|call| call["id"].clone())
            .unwrap_or_default();
        router.feed(answer(&id, serde_json::json!({"targetId": "T"}))?);
        let attach = sent(&mut router)?;
        let id = attach
            .first()
            .map(|call| call["id"].clone())
            .unwrap_or_default();
        router.feed(answer(&id, serde_json::json!({"sessionId": "S"}))?);
        let calls = sent(&mut router)?;
        Ok((router, calls))
    };
    let (plain, calls) = attached(false)?;
    assert!(plain.ready(), "an ungated page waits for nothing");
    assert!(!calls.iter().any(|call| call["method"] == "Fetch.enable"));
    let (mut router, calls) = attached(true)?;
    let pause = calls.iter().find(|call| call["method"] == "Fetch.enable");
    let pause = pause.ok_or("a gated page asked for no pause")?;
    let every = serde_json::json!([{"urlPattern": "*", "requestStage": "Request"}]);
    assert_eq!(pause["params"]["patterns"], every);
    assert!(
        router.attached() && !router.ready(),
        "ready before the engine answered"
    );
    router.feed(answer(&pause["id"], serde_json::json!({}))?);
    assert!(router.ready());
    let (mut refused, calls) = attached(true)?;
    let pause = calls.iter().find(|call| call["method"] == "Fetch.enable");
    let id = pause.map(|call| call["id"].clone()).unwrap_or_default();
    let no: CdpMessage = serde_json::from_value(
        serde_json::json!({"id": id, "error": {"code": -32601, "message": "no such method"}}),
    )?;
    let failed = refused.feed(no);
    assert_eq!(
        failed,
        Some(Update::Failed("Fetch.enable: no such method".to_owned()))
    );
    assert!(
        !refused.ready(),
        "an engine that will not pause is never ready"
    );
    Ok(())
}
