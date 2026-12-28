use std::path::Path;

use serde_json::{Value, json};

use crate::model::{Language, TrustProfile};

const NONE: &[(&str, &str)] = &[];
// A project's `.cargo/config.toml` may name a program to run in rustc's place; these win over it.
const RUST_OFFLINE: &[(&str, &str)] = &[
    ("CARGO_NET_OFFLINE", "true"),
    ("RUSTC", "rustc"),
    ("RUSTC_WRAPPER", ""),
    ("RUSTC_WORKSPACE_WRAPPER", ""),
    ("RUSTDOC", "rustdoc"),
    ("CARGO_ENCODED_RUSTFLAGS", ""),
    ("CARGO_ENCODED_RUSTDOCFLAGS", ""),
];
// Incident: gopls 0.25 answers "no views" with GOSUMDB=off; GOPROXY=off alone blocks dependency downloads.
const GO_OFFLINE: &[(&str, &str)] = &[
    ("GOPROXY", "off"),
    ("GOTOOLCHAIN", "local"),
    // `-toolexec` there would run the project's program; `-buildvcs` would run git.
    ("GOFLAGS", "-buildvcs=false"),
];

fn no_offline(_: TrustProfile) -> &'static [(&'static str, &'static str)] {
    NONE
}

fn rust_offline(trust: TrustProfile) -> &'static [(&'static str, &'static str)] {
    match trust {
        TrustProfile::Restricted => RUST_OFFLINE,
        TrustProfile::Convenient => NONE,
    }
}

fn go_offline(trust: TrustProfile) -> &'static [(&'static str, &'static str)] {
    match trust {
        TrustProfile::Restricted => GO_OFFLINE,
        TrustProfile::Convenient => NONE,
    }
}

/// What more a server is started with where nobody trusted the folder.
pub fn restricted_args(language: &crate::model::LanguageRef) -> impl Iterator<Item = &'static str> {
    // A project's own `.clangd` may name the compiler that is run.
    (language.program() == "clangd")
        .then_some("--enable-config=false")
        .into_iter()
}

/// Whether a server of `language` reads files that end so. Incident: C++ includes a `.h` that the
/// C server answers for, and a header that broke was told to that one alone.
pub fn reads(language: &crate::model::LanguageRef, extension: &str) -> bool {
    let program = Path::new(language.program());
    let mut kin = LANGUAGES
        .iter()
        .filter(|kin| program.ends_with(kin.program));
    language.has_extension(extension) || kin.any(|kin| kin.extensions.contains(&extension))
}

fn no_project_code(trust: TrustProfile) -> Value {
    match trust {
        TrustProfile::Restricted => {
            json!({"cargo": {"buildScripts": {"enable": false}}, "procMacro": {"enable": false}, "checkOnSave": false})
        }
        TrustProfile::Convenient => json!({}),
    }
}

fn python_workspace(trust: TrustProfile) -> Value {
    json!({"untrustedWorkspace": matches!(trust, TrustProfile::Restricted)})
}

/// Its own answer to a question about problems, so an empty one is known from one still to come.
fn go_options(_: TrustProfile) -> Value {
    json!({"pullDiagnostics": true})
}

/// Fetching types a project did not install is a download nobody asked for.
fn typescript_options(_: TrustProfile) -> Value {
    json!({"disableAutomaticTypingAcquisition": true})
}

fn no_options(_: TrustProfile) -> Value {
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
        inherit: &[
            "RUSTUP_HOME",
            "CARGO_HOME",
            "RUSTUP_TOOLCHAIN",
            "CARGO_TARGET_DIR",
        ],
        offline: rust_offline,
        options: no_project_code,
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
        inherit: &["VIRTUAL_ENV"],
        offline: no_offline,
        options: python_workspace,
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
        inherit: &["CPATH", "C_INCLUDE_PATH", "SDKROOT", "DEVELOPER_DIR"],
        offline: no_offline,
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
        inherit: &["CPATH", "CPLUS_INCLUDE_PATH", "SDKROOT", "DEVELOPER_DIR"],
        offline: no_offline,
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
        inherit: &["NODE_PATH"],
        offline: no_offline,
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
        inherit: &["NODE_PATH"],
        offline: no_offline,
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
        inherit: &[
            "GOCACHE",
            "GOMODCACHE",
            "GOPATH",
            "GOPROXY",
            "GOSUMDB",
            "GOTOOLCHAIN",
            "GOROOT",
            "GOFLAGS",
            "GO111MODULE",
            "GOWORK",
        ],
        offline: go_offline,
        options: go_options,
    },
];
