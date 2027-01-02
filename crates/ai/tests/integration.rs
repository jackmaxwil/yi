//! Every integration test of the crate in one binary, so an edit below yi-ai links one test
//! binary here, not thirteen. Cargo.toml sets `autotests = false`, so a new file here runs only
//! once it has a line below.
#[path = "../../types/tests/support/scratch.rs"]
mod scratch;

mod anthropic_mapper;
mod build_params_conformance;
mod catalog_timeout;
#[path = "../../types/tests/support/model.rs"]
mod common;
mod compat;
mod cursor_frames;
mod decide;
mod effort_catalog;
mod exa_search;
mod faux_events;
mod fireworks;
mod harness;
mod images;
mod kimi_catalog;
mod kimi_wire;
mod leak;
#[path = "../../types/tests/support/loopback.rs"]
mod loopback;
#[path = "../../types/tests/support/loopback_server.rs"]
mod loopback_server;
mod lyber_request;
mod model_headers;
mod oauth;
mod openai_mapper;
mod openai_responses;
mod openrouter;
#[path = "support/plain.rs"]
mod plain;
mod provider_stream;
mod proxy;
mod proxy_bypass;
mod pump_stop;
mod quota;
mod read_timeout;
mod recommend;
mod refresh;
mod resend;
mod strict_tools;
mod strip;
mod structured;
#[path = "../../types/tests/support/threads.rs"]
mod threads;
mod tool_args_stream;
mod tool_choice;
mod web_search;
