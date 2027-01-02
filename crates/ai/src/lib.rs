#![forbid(unsafe_code)]
#![deny(clippy::string_slice)]

#[cfg(test)]
#[path = "../../types/tests/support/threads.rs"]
mod threads;
mod websocket;

pub mod anthropic;
pub mod auth;
pub mod breakpoints;
pub mod catalog;
pub mod cloudcode;
pub mod codex_models;
pub mod compat;
pub mod cursor;
pub mod decide;
mod delta;
pub mod faux;
pub mod kimi;
pub use yi_oauth::flow::{codex_client_user_agent, codex_user_agent, desktop_opener};
pub use yi_oauth::tls;
pub use yi_types::json_salvage;
pub mod leak;
pub mod openai;
pub mod openai_responses;
pub mod quota;
pub(crate) mod reasoning;
pub mod recommend;
pub mod refresh;
pub mod request;
pub mod retry;
pub use yi_oauth::roots;
pub mod exa;
pub mod search;

pub mod schema;
pub mod settle;
mod slot;
pub mod sse;
pub mod transform;

pub(crate) use yi_types::event::AssistantMessageEvent as EventOut;
