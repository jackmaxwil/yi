use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use yi_lsp::model::{LanguageRef, Spot};
use yi_runtime::lsp_service::{LspService, Operation, Query, resolve_provider};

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
    if resolve_provider(settings.lsp.as_ref()) == yi_types::config::LspProvider::Ripwire {
        eprintln!("error: lsp.provider is ripwire; choose lsp for language-server queries");
        return 2;
    }
    let root = match crate::effective_cwd(args).canonicalize() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("error: {error}");
            return 1;
        }
    };
    let service = LspService::configured(settings.lsp.as_ref(), crate::home());
    let query = Query {
        text: (operation == Operation::Rename).then(|| rename_name(address)),
        ..Query::new(operation, &spot, &root)
    };
    match service.for_model(&query) {
        Ok((result, provenance)) => {
            if args.json {
                let said = json!({"operation": operation.as_str(), "provenance": provenance, "status": service.servers(), "result": result});
                println!("{}", plain(&said.to_string()));
            } else {
                println!("[lsp {provenance}]");
                match result {
                    Value::String(text) => println!("{}", plain(&text)),
                    result => match serde_json::to_string_pretty(&result) {
                        Ok(text) => println!("{}", plain(&text)),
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
            eprintln!("error: {}", plain(&error.to_string()));
            1
        }
    }
}

fn servers(json: bool) -> i32 {
    let languages = match yi_lsp::config::language_refs(crate::config().lsp.as_ref()) {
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
                let (program, installed) = resolved(language);
                json!({
                    "server": language.server(),
                    "language": language.language(),
                    "extensions": language.extensions(),
                    "program": language.program(),
                    "installed": installed == INSTALLED,
                    "resolvedProgram": program,
                })
            })
            .collect();
        println!("{}", Value::Array(rows));
        return 0;
    }
    for language in languages {
        let (program, installed) = resolved(&language);
        println!(
            "{} · {} · {} · {}",
            language.server(),
            language.language(),
            installed,
            program.as_deref().map_or_else(
                || language.program().to_owned(),
                |path| path.display().to_string()
            ),
        );
    }
    0
}

const INSTALLED: &str = "installed";

/// The program of a server and how it stands. One of a project's own is not installed: it runs
/// for that project alone, once its folder is trusted.
fn resolved(language: &LanguageRef) -> (Option<PathBuf>, &'static str) {
    let here = std::env::current_dir().unwrap_or_default();
    // The home folder is no project, so what stands in it is judged from the root.
    let outside = |at: &Path| yi_lsp::server::outside(at, Path::new("/"));
    let found = yi_lsp::server::find(language.program(), &here, outside)
        .or_else(|| yi_runtime::lsp_distribution::managed_program(crate::home(), language));
    if found.is_some() {
        return (found, INSTALLED);
    }
    match yi_lsp::server::which(language.program(), &here) {
        Some(own) => (Some(own), "a project's own"),
        None => (None, "missing"),
    }
}

/// What a server wrote without the characters that drive a terminal.
fn plain(text: &str) -> String {
    let shows = |c: &char| !c.is_control() || matches!(c, '\n' | '\t');
    text.chars().filter(shows).collect()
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
        .ok_or_else(|| format!("no {name} from 1 in the place; write <path:line:col>, and :<newName> after it for rename"))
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
