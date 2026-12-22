//! The CDP conversation as a state machine over messages: no process, no clock, so a recorded
//! pipe transcript replays through it exactly as Chrome's live output does.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use yi_types::cdp::{
    CdpCommand, CdpMessage, KeyInput, MouseInput, NavigationHistory, ScreencastFrame,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Update {
    /// A screencast frame as Chrome sent it, base64: PNG, or JPEG after [`Router::lossy`].
    Frame(String),
    Url(String),
    /// A navigation Chrome could not finish; the page stays usable.
    NavigateFailed(String),
    /// One frame from Chrome was refused (over the cap, or not CDP); the browser carries on.
    Skipped(String),
    Failed(String),
    /// The page's own script threw or logged an error; only a watching router reports it.
    PageError(String),
    /// The answer to a command sent with [`Router::raw`], by its id: the result, or the
    /// engine's own error message.
    Answer(u64, Result<Value, String>),
}

/// The JPEG quality a lossy screencast is sent at.
const JPEG_QUALITY: u8 = 50;
/// What a page opened for a phone is told it runs in, so a site serves its phone layout.
const PHONE: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) \
AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Mobile/15E148 Safari/604.1";
/// Incident: Moli never sends `Runtime.exceptionThrown`, so an uncaught error reaches the
/// router only as this listener's `console.error`, installed before the page's own scripts.
const LISTENER: &str = "addEventListener('error',e=>console.error('uncaught: '+e.message));\
addEventListener('unhandledrejection',e=>console.error('unhandled: '+e.reason))";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Waiting {
    Target,
    Attach,
    Navigate,
    History(i64),
    Raw,
    /// The request pause a gated page asked for.
    Gate,
    /// One picture at the device's own pixels.
    Still,
    Other,
}

pub struct Router {
    next: u64,
    waiting: BTreeMap<u64, (Waiting, String)>,
    session: Option<String>,
    queued: Vec<CdpCommand>,
    size: (u32, u32),
    scale: u32,
    watching: bool,
    frozen: bool,
    gated: bool,
    phone: bool,
    /// The JPEG quality frames are asked for at; none asks for PNG.
    jpeg: bool,
    /// The engine answered that it pauses requests.
    pausing: bool,
}

impl Router {
    /// Opens `url` in a new page target; frames start once it is attached. `size` is the
    /// viewport in CSS pixels and `scale` the display's pixel ratio.
    pub fn new(url: &str, size: (u32, u32), scale: u32) -> Self {
        let mut router = Self {
            next: 0,
            waiting: BTreeMap::new(),
            session: None,
            queued: Vec::new(),
            size,
            scale: scale.max(1),
            watching: false,
            frozen: false,
            gated: false,
            phone: false,
            jpeg: false,
            pausing: false,
        };
        router.call(
            Waiting::Target,
            "Target.createTarget",
            json!({ "url": url }),
        );
        router
    }

    /// Reports the page's script errors as [`Update::PageError`]; set before the page attaches.
    pub fn watch(&mut self) {
        self.watching = true;
    }

    /// Pauses every request the page makes, for the launcher's gate to answer; set before the
    /// page attaches. An engine that refuses fails the page: nothing loads ungated.
    pub fn gate(&mut self) {
        self.gated = true;
    }

    /// Tells every site the page is on a phone; set before the page attaches.
    pub fn phone(&mut self) {
        self.phone = true;
    }

    /// Asks for one picture at the device's own pixels, which comes as an [`Update::Frame`].
    pub fn still(&mut self) {
        if !self.frozen && self.scale > 1 {
            let mut still = json!({"format": "png"});
            if self.jpeg {
                still = json!({"format": "jpeg", "quality": JPEG_QUALITY});
            }
            self.page_call(Waiting::Still, "Page.captureScreenshot", still);
        }
    }

    /// Asks for JPEG frames until the next page view, which starts as PNG again: a photograph
    /// is a tenth the bytes as JPEG, a flat page fewer as PNG. The screencast restarts once.
    pub fn lossy(&mut self) {
        if !std::mem::replace(&mut self.jpeg, true) && self.session.is_some() {
            self.cast();
        }
    }

    /// Stops the screencast; the last frame stays the page's picture until [`Router::thaw`].
    pub fn freeze(&mut self) {
        if !self.frozen && self.session.is_some() {
            self.call(Waiting::Other, "Page.stopScreencast", json!({}));
        }
        self.frozen = true;
    }

    pub fn thaw(&mut self) {
        self.frozen = false;
        if self.session.is_some() {
            self.cast();
        }
    }
    pub fn take(&mut self) -> Vec<CdpCommand> {
        std::mem::take(&mut self.queued)
    }

    /// True once the page is attached and, when gated, the engine has answered that it pauses
    /// every request: a page sent anywhere before then could load one unjudged.
    #[must_use]
    pub fn ready(&self) -> bool {
        self.session.is_some() && (!self.gated || self.pausing)
    }

    /// True once the page target is attached and page commands can be sent.
    #[must_use]
    pub fn attached(&self) -> bool {
        self.session.is_some()
    }

    /// Sends any CDP command and returns its id; the answer arrives as [`Update::Answer`].
    /// `Browser.*` and `Target.*` go to the browser, every other domain to the page.
    pub fn raw(&mut self, method: &str, params: Value) -> u64 {
        let browser_level = method.starts_with("Browser.") || method.starts_with("Target.");
        let session = std::mem::take(&mut self.session);
        if !browser_level {
            self.session.clone_from(&session);
        }
        self.call(Waiting::Raw, method, params);
        self.session = session;
        self.next
    }

    fn call(&mut self, waiting: Waiting, method: &str, params: Value) {
        self.next = self.next.saturating_add(1);
        self.waiting.insert(self.next, (waiting, method.to_owned()));
        self.queued.push(CdpCommand {
            id: self.next,
            method: method.to_owned(),
            params,
            session_id: self.session.clone(),
        });
    }

    pub fn feed(&mut self, message: CdpMessage) -> Option<Update> {
        if let Some(id) = message.id {
            let (waiting, method) = self.waiting.remove(&id)?;
            if waiting == Waiting::Raw {
                let answer = match message.error {
                    Some(error) => Err(error.message),
                    None => Ok(message.result),
                };
                return Some(Update::Answer(id, answer));
            }
            if let Some(error) = message.error {
                // Invariant: a navigation Chrome refused is a page outcome, never a dead engine.
                if waiting == Waiting::Navigate {
                    return Some(Update::NavigateFailed(error.message));
                }
                // The screencast's own frame stays when the sharper one is refused.
                if waiting == Waiting::Still {
                    return None;
                }
                return Some(Update::Failed(format!("{method}: {}", error.message)));
            }
            return self.answered(waiting, &message.result);
        }
        match message.method.as_deref() {
            Some("Page.screencastFrame") => {
                let frame: ScreencastFrame = serde_json::from_value(message.params).ok()?;
                let ack = json!({ "sessionId": frame.session_id });
                self.call(Waiting::Other, "Page.screencastFrameAck", ack);
                Some(Update::Frame(frame.data))
            }
            Some("Page.frameNavigated") => {
                let frame = message.params.get("frame")?;
                if frame.get("parentId").is_some() {
                    return None;
                }
                let url = frame.get("url")?.as_str()?.to_owned();
                // One restart a page view: the new page starts as PNG whatever the last was.
                self.jpeg = false;
                self.cast();
                Some(Update::Url(url))
            }
            Some("Target.detachedFromTarget" | "Inspector.detached") => {
                Some(Update::Failed("the page closed".to_owned()))
            }
            Some("Runtime.consoleAPICalled") if message.params["type"] == "error" => {
                let args = message.params["args"].as_array()?;
                let said: Vec<String> = args
                    .iter()
                    .map(|arg| match &arg["value"] {
                        Value::String(text) => text.clone(),
                        Value::Null => arg["description"].as_str().unwrap_or("").to_owned(),
                        other => other.to_string(),
                    })
                    .collect();
                Some(Update::PageError(said.join(" ")))
            }
            Some("Runtime.exceptionThrown") => {
                let details = &message.params["exceptionDetails"];
                let text = details["exception"]["description"]
                    .as_str()
                    .or_else(|| details["text"].as_str())?;
                Some(Update::PageError(text.to_owned()))
            }
            _ => None,
        }
    }

    fn answered(&mut self, waiting: Waiting, result: &Value) -> Option<Update> {
        match waiting {
            Waiting::Target => {
                let target = result.get("targetId")?.clone();
                let params = json!({ "targetId": target, "flatten": true });
                self.call(Waiting::Attach, "Target.attachToTarget", params);
            }
            Waiting::Attach => {
                self.session = Some(result.get("sessionId")?.as_str()?.to_owned());
                if self.gated {
                    let all = json!({"patterns": [{"urlPattern": "*", "requestStage": "Request"}]});
                    self.call(Waiting::Gate, "Fetch.enable", all);
                }
                self.call(Waiting::Other, "Page.enable", json!({}));
                if self.watching {
                    self.call(Waiting::Other, "Runtime.enable", json!({}));
                    let script = json!({ "source": LISTENER });
                    self.call(
                        Waiting::Other,
                        "Page.addScriptToEvaluateOnNewDocument",
                        script,
                    );
                }
                if self.phone {
                    let agent = json!({"userAgent": PHONE, "platform": "iPhone"});
                    self.call(Waiting::Other, "Emulation.setUserAgentOverride", agent);
                    let touch = json!({"enabled": true, "maxTouchPoints": 5});
                    self.call(Waiting::Other, "Emulation.setTouchEmulationEnabled", touch);
                }
                self.resize(self.size, self.scale);
            }
            Waiting::Still => {
                return Some(Update::Frame(result.get("data")?.as_str()?.to_owned()));
            }
            Waiting::Navigate => {
                let error = result.get("errorText").and_then(Value::as_str);
                return error
                    .filter(|text| !text.is_empty())
                    .map(|text| Update::NavigateFailed(text.to_owned()));
            }
            Waiting::History(step) => {
                let history: NavigationHistory = serde_json::from_value(result.clone()).ok()?;
                let at = usize::try_from(history.current_index.checked_add(step)?).ok()?;
                let entry = history.entries.get(at)?.id;
                let params = json!({ "entryId": entry });
                self.call(Waiting::Other, "Page.navigateToHistoryEntry", params);
            }
            Waiting::Gate => self.pausing = true,
            Waiting::Raw | Waiting::Other => {}
        }
        None
    }

    /// The page's viewport in CSS pixels at `scale` device pixels each; frames come back at
    /// the device size.
    pub fn resize(&mut self, (width, height): (u32, u32), scale: u32) {
        (self.size, self.scale) = ((width, height), scale.max(1));
        if self.session.is_none() {
            return;
        }
        // Never `mobile`: a page with no viewport tag would be laid out 980 wide and shrunk to fit.
        let mut metrics = json!({
            "width": width, "height": height, "deviceScaleFactor": self.scale, "mobile": false,
        });
        if self.phone {
            (metrics["screenWidth"], metrics["screenHeight"]) = (json!(width), json!(height));
        }
        self.call(
            Waiting::Other,
            "Emulation.setDeviceMetricsOverride",
            metrics,
        );
        self.cast();
    }

    /// Incident: after a cross-document navigation headless Chrome sent no frame until the
    /// screencast restarted, and it refuses a start while one runs, so a start follows a stop.
    fn cast(&mut self) {
        if self.frozen {
            return;
        }
        let (width, height) = (
            self.size.0.saturating_mul(self.scale),
            self.size.1.saturating_mul(self.scale),
        );
        self.call(Waiting::Other, "Page.stopScreencast", json!({}));
        let mut cast = json!({
            "format": "png", "maxWidth": width, "maxHeight": height, "everyNthFrame": 1,
        });
        if self.jpeg {
            (cast["format"], cast["quality"]) = (json!("jpeg"), json!(JPEG_QUALITY));
        }
        self.call(Waiting::Other, "Page.startScreencast", cast);
    }

    /// Invariant: Chrome rejects a page command with no session, so input before the attach
    /// answer is dropped rather than sent.
    fn page_call(&mut self, waiting: Waiting, method: &str, params: Value) {
        if self.session.is_some() {
            self.call(waiting, method, params);
        }
    }

    pub fn navigate(&mut self, url: &str) {
        self.page_call(Waiting::Navigate, "Page.navigate", json!({ "url": url }));
    }

    /// Back is -1 and forward +1; a step past either end of the history does nothing.
    pub fn go(&mut self, step: i64) {
        self.page_call(
            Waiting::History(step),
            "Page.getNavigationHistory",
            json!({}),
        );
    }

    pub fn reload(&mut self) {
        self.page_call(Waiting::Other, "Page.reload", json!({}));
    }

    pub fn mouse(&mut self, input: &MouseInput) {
        let params = serde_json::to_value(input).unwrap_or_default();
        self.page_call(Waiting::Other, "Input.dispatchMouseEvent", params);
    }

    pub fn key(&mut self, input: &KeyInput) {
        let params = serde_json::to_value(input).unwrap_or_default();
        self.page_call(Waiting::Other, "Input.dispatchKeyEvent", params);
    }

    pub fn insert_text(&mut self, text: &str) {
        self.page_call(Waiting::Other, "Input.insertText", json!({ "text": text }));
    }
}
