use serde_json::{Value, json};

use crate::model::{Language, TrustProfile};

const NONE: &[(&str, &str)] = &[];
const RUST_OFFLINE: &[(&str, &str)] = &[("CARGO_NET_OFFLINE", "true")];
// Incident: gopls 0.25 answers "no views" with GOSUMDB=off; GOPROXY=off alone blocks dependency downloads.
const GO_OFFLINE: &[(&str, &str)] = &[("GOPROXY", "off")];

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

fn no_options(_: TrustProfile) -> Value {
    json!({})
}

pub const LANGUAGES: &[Language] = &[
    Language {
        server: "rust-analyzer",
        language: "Rust",
        id: "rust",
        quiescent: true,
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
        extensions: &["ts", "tsx", "mts", "cts"],
        program: "typescript-language-server",
        args: &["--stdio"],
        inherit: &["NODE_PATH"],
        offline: no_offline,
        options: no_options,
    },
    Language {
        server: "javascript",
        language: "JavaScript",
        id: "javascript",
        quiescent: false,
        extensions: &["js", "jsx", "mjs", "cjs"],
        program: "typescript-language-server",
        args: &["--stdio"],
        inherit: &["NODE_PATH"],
        offline: no_offline,
        options: no_options,
    },
    Language {
        server: "gopls",
        language: "Go",
        id: "go",
        quiescent: false,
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
        options: no_options,
    },
];
