//! A host browser page for a paired device: three verbs in, one notification out.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Opens a browser page on the host for a paired device; frames come back as [`PAGE_METHOD`].
pub const PAGE_OPEN_METHOD: &str = "_yi/page_open";
/// One input to an open page, or the newest frame its watcher drew; a notification or a request.
pub const PAGE_INPUT_METHOD: &str = "_yi/page_input";
pub const PAGE_CLOSE_METHOD: &str = "_yi/page_close";
/// The three verbs a client sends about a page, which the daemon stamps and a worker serves.
pub const PAGE_VERBS: [&str; 3] = [PAGE_OPEN_METHOD, PAGE_INPUT_METHOD, PAGE_CLOSE_METHOD];
/// The notification a page's watcher hears: a frame, the address it landed on, or why it closed.
pub const PAGE_METHOD: &str = "_yi/page";
/// The largest `html` body `_yi/page_open` carries, in bytes: the host refuses one byte more.
pub const MAX_HTML: usize = 1 << 20;
/// The most characters of an element's own text, and of its HTML, that an answer to
/// [`PageInput::Ask`] carries.
pub const ELEMENT_WORDS: usize = 512;
pub const ELEMENT_HTML: usize = 2_000;

/// `_yi/page_open` params: `page` is the device's own number, `url` an http(s) address or `html`
/// a body the host serves. `peer` is the daemon's stamp, the paired name, never the sender's.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPageOpenParams {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub page: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    /// The viewport in CSS pixels and device pixels per CSS pixel; unset is 390 by 700 at 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer: Option<String>,
    /// True when the client reads a JPEG frame; unset, every frame is a PNG whatever its size.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub jpeg: bool,
    /// True when the page is shown on a phone: sites are told so, and serve their phone layout.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub phone: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/page_input` and `_yi/page_close` params. `seen` is the newest frame drawn: the next is
/// sent once the one sent is seen. Neither is a keep-alive. `all`, `graceMs` are the daemon's.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPageInputParams {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub page: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<PageInput>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grace_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// What a finger or a key does to a page; points are CSS pixels from the viewport's corner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PageInput {
    /// A press and a release at one point.
    Tap {
        x: u32,
        y: u32,
    },
    /// The wheel at a point: positive `dy` scrolls the page down.
    Scroll {
        x: u32,
        y: u32,
        dx: i32,
        dy: i32,
    },
    /// A named key, as the DOM names it: `Enter`, `Backspace`, `ArrowLeft`.
    Key {
        key: String,
    },
    Text {
        text: String,
    },
    /// Goes to another address in the same page, judged as the open was.
    Go {
        url: String,
    },
    Back,
    Forward,
    Reload,
    Size {
        width: u32,
        height: u32,
        scale: u32,
    },
    /// Design mode's question: `args` is data for the host's own script, never script itself.
    /// The answer comes back under `id` as [`AcpPageNote::answer`].
    Ask {
        id: u64,
        #[serde(default)]
        args: Map<String, Value>,
    },
    /// A kind a newer client sent; the host refuses it by name.
    #[serde(other)]
    Other,
}

/// The answer to one [`PageInput::Ask`]: what the page engine evaluated, or why it did not.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageAnswer {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A `_yi/page` notification. `data` is one frame in base64, PNG or JPEG, numbered by `seq`; `after`
/// counts the inputs the page had taken when it was painted, `dropped` the frames it replaced.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPageNote {
    pub session_id: String,
    pub page: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    #[serde(default)]
    pub after: u64,
    #[serde(default)]
    pub dropped: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// A navigation that failed or an error the page's own script threw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<PageAnswer>,
    /// Why the page is gone; nothing follows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
