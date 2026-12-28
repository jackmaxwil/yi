use std::path::Path;

use serde_json::{Value, json};

use crate::model::Language;

/// Whether a server of `language` reads files that end so. Incident: C++ includes a `.h` that the
/// C server answers for, and a header that broke was told to that one alone.
pub fn reads(language: &crate::model::LanguageRef, extension: &str) -> bool {
    let program = Path::new(language.program());
    let mut kin = LANGUAGES
        .iter()
        .filter(|kin| program.ends_with(kin.program));
    language.has_extension(extension) || kin.any(|kin| kin.extensions.contains(&extension))
}

/// Its own answer to a question about problems, so an empty one is known from one still to come.
fn go_options() -> Value {
    json!({"pullDiagnostics": true})
}

/// Fetching types a project did not install is a download nobody asked for.
fn typescript_options() -> Value {
    json!({"disableAutomaticTypingAcquisition": true})
}

fn no_options() -> Value {
    json!({})
}

pub const LANGUAGES: &[Language] = &[
    Language {
        server: "rust-analyzer",
        language: "Rust",
        id: "rust",
        quiescent: true,
        saves: false,
        extensions: &["rs"],
        program: "rust-analyzer",
        args: &[],
        options: no_options,
    },
    Language {
        server: "ty",
        language: "Python",
        id: "python",
        quiescent: false,
        saves: false,
        extensions: &["py", "pyi"],
        program: "ty",
        args: &["server"],
        options: no_options,
    },
    Language {
        server: "clangd-c",
        language: "C",
        id: "c",
        quiescent: false,
        saves: true,
        extensions: &["c", "h"],
        program: "clangd",
        args: &["--background-index=false"],
        options: no_options,
    },
    Language {
        server: "clangd-cpp",
        language: "C++",
        id: "cpp",
        quiescent: false,
        saves: true,
        extensions: &["cc", "cpp", "cxx", "hh", "hpp", "hxx", "m", "mm"],
        program: "clangd",
        args: &["--background-index=false"],
        options: no_options,
    },
    Language {
        server: "typescript",
        language: "TypeScript",
        id: "typescript",
        quiescent: false,
        saves: false,
        extensions: &["ts", "tsx", "mts", "cts"],
        program: "typescript-language-server",
        args: &["--stdio"],
        options: typescript_options,
    },
    Language {
        server: "javascript",
        language: "JavaScript",
        id: "javascript",
        quiescent: false,
        saves: false,
        extensions: &["js", "jsx", "mjs", "cjs"],
        program: "typescript-language-server",
        args: &["--stdio"],
        options: typescript_options,
    },
    Language {
        server: "gopls",
        language: "Go",
        id: "go",
        quiescent: false,
        saves: false,
        extensions: &["go"],
        program: "gopls",
        args: &["serve"],
        options: go_options,
    },
];
