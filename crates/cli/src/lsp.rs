use std::path::PathBuf;

use serde_json::{Value, json};
use yi_lsp::model::{LanguageRef, Spot};
use yi_runtime::lsp_service::{LspService, Operation, resolve_provider, trust_profile};

pub(crate) fn run(args: &crate::Args) -> i32 {
    let input = args.prompt.trim();
    let mut words = input.splitn(2, char::is_whitespace);
    let verb = words.next().unwrap_or_default();
    let address = words.next().unwrap_or_default().trim();
    if verb == "install" {
        if address != "typescript" && address != "javascript" {
            return usage();
        }
        return match yi_runtime::lsp_distribution::install_typescript(crate::home()) {
            Ok(path) => {
                println!("installed TypeScript server at {}", path.display());
                0
            }
            Err(error) => {
                eprintln!("error: {error}");
                1
            }
        };
    }
    if verb == "servers" {
        if !address.is_empty() {
            return usage();
        }
        return servers(args.json);
    }
    let operation = match verb {
        "hover" => Operation::Hover,
        "definition" => Operation::Definition,
        "references" => Operation::References,
        "diagnostics" => Operation::Diagnostics,
        "codeActions" => Operation::CodeActions,
        "rename" => Operation::Rename,
        _ => return usage(),
    };
    let spot = match spot(address, operation) {
        Ok(spot) => spot,
        Err(error) => {
            eprintln!("error: {error}");
            return 2;
        }
    };
    let settings = crate::config();
    if resolve_provider(settings.lsp.as_ref(), crate::home())
        == yi_types::config::LspProvider::Ripwire
    {
        eprintln!("error: lsp.provider is ripwire; choose auto or lsp for language-server queries");
        return 2;
    }
    let root = match crate::effective_cwd(args).canonicalize() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("error: {error}");
            return 1;
        }
    };
    let mut service = LspService::new();
    service.set_admission(
        crate::home(),
        settings
            .lsp
            .as_ref()
            .and_then(|config| config.max_servers)
            .unwrap_or(8),
    );
    service.set_languages_result(yi_runtime::lsp_config::language_refs(settings.lsp.as_ref()));
    service.set_trust(trust_profile(settings.lsp.as_ref()));
    service.set_multi_server(
        settings
            .lsp
            .as_ref()
            .and_then(|config| config.multi_server)
            .unwrap_or(false),
        crate::home(),
        settings
            .lsp
            .as_ref()
            .and_then(|config| config.max_servers)
            .unwrap_or(8),
    );
    let new_name = (operation == Operation::Rename).then(|| rename_name(address));
    match service.execute_named(operation, &spot, &root, new_name.as_deref()) {
        Ok(result) => {
            if let Err(error) = yi_runtime::lsp_tool::authorize_locations(&result, &root, &[]) {
                eprintln!("error: {error}");
                return 1;
            }
            let provenance = service.provenance(&spot.path);
            if args.json {
                println!(
                    "{}",
                    json!({"operation": operation.as_str(), "provenance": provenance, "status": service.status(), "result": result})
                );
            } else {
                println!("[lsp {provenance}]");
                match result {
                    Value::String(text) => println!("{text}"),
                    result => match serde_json::to_string_pretty(&result) {
                        Ok(text) => println!("{text}"),
                        Err(error) => {
                            eprintln!("error: {error}");
                            return 1;
                        }
                    },
                }
            }
            0
        }
        Err(error) => {
            eprintln!("error: {error}");
            1
        }
    }
}

fn servers(json: bool) -> i32 {
    let languages = match yi_runtime::lsp_config::language_refs(crate::config().lsp.as_ref()) {
        Ok(languages) => languages,
        Err(error) => {
            eprintln!("error: {error}");
            return 1;
        }
    };
    if json {
        let rows: Vec<Value> = languages
            .iter()
            .map(|language| {
                let program = resolved(language);
                json!({
                    "server": language.server(),
                    "language": language.language(),
                    "extensions": language.extensions(),
                    "program": language.program(),
                    "installed": program.is_some(),
                    "resolvedProgram": program,
                })
            })
            .collect();
        println!("{}", Value::Array(rows));
        return 0;
    }
    for language in languages {
        let program = resolved(&language);
        println!(
            "{} · {} · {} · {}",
            language.server(),
            language.language(),
            if program.is_some() {
                "installed"
            } else {
                "missing"
            },
            program.as_deref().map_or_else(
                || language.program().to_owned(),
                |path| path.display().to_string()
            ),
        );
    }
    0
}

fn resolved(language: &LanguageRef) -> Option<PathBuf> {
    yi_lsp::server::which(language.program())
        .or_else(|| yi_runtime::lsp_distribution::managed_program(crate::home(), language))
}

fn spot(address: &str, operation: Operation) -> Result<Spot, String> {
    if address.is_empty() {
        return Err("a file address is required".into());
    }
    if operation == Operation::Diagnostics {
        return Ok(Spot {
            path: address.to_owned(),
            line: 1,
            col: 1,
        });
    }
    let mut parts = if operation == Operation::Rename {
        address.rsplitn(4, ':')
    } else {
        address.rsplitn(3, ':')
    };
    if operation == Operation::Rename {
        parts.next();
    }
    let col = positive(parts.next().unwrap_or_default(), "column")?;
    let line = positive(parts.next().unwrap_or_default(), "line")?;
    let path = parts.next().unwrap_or_default();
    if path.is_empty() {
        return Err(format!("{address:?} is not <path>:<line>:<column>"));
    }
    Ok(Spot {
        path: path.to_owned(),
        line,
        col,
    })
}

fn rename_name(address: &str) -> String {
    address.rsplit(':').next().unwrap_or_default().to_owned()
}

fn positive(text: &str, name: &str) -> Result<usize, String> {
    text.parse::<usize>()
        .ok()
        .filter(|value| *value > 0)
        .ok_or_else(|| format!("{name} must be a positive integer"))
}

fn usage() -> i32 {
    eprintln!(
        "usage: yi lsp servers | install typescript | diagnostics <path> | hover <path:line:col> | definition <path:line:col> | references <path:line:col> | codeActions <path:line:col> | rename <path:line:col:newName>"
    );
    2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_keeps_colons_in_its_path_and_requires_positive_positions() {
        let parsed = spot("src:a/file.rs:12:8", Operation::Hover);
        assert_eq!(
            parsed.map(|spot| (spot.path, spot.line, spot.col)),
            Ok(("src:a/file.rs".into(), 12, 8))
        );
        assert!(spot("src/lib.rs:0:8", Operation::Hover).is_err());
        assert_eq!(rename_name("src:a/file.ts:1:11:Account"), "Account");
        assert_eq!(
            spot("src/lib.rs", Operation::Diagnostics).map(|spot| spot.line),
            Ok(1)
        );
    }
}
