use crate::{Args, effective_cwd, home};

pub fn run(args: &Args) -> i32 {
    let cwd = effective_cwd(args);
    let root = yi_runtime::ext::git_root(&cwd).unwrap_or(cwd.clone());
    let gate = yi_runtime::TrustGate::new(home());
    match args.prompt.trim() {
        "list" => {
            for (root, count) in gate.grants() {
                println!("{root}  ({count} sources)");
            }
            0
        }
        command if command.starts_with("skill ") || command.starts_with("revoke-skill ") => {
            let Some((which, name)) = command.split_once(' ') else {
                return 1;
            };
            let found = (yi_runtime::skills::discover(&cwd, home()).into_iter())
                .find(|skill| skill.name == name);
            let result = match (which, found) {
                ("revoke-skill", None) => gate
                    .revoke_skill(&root, name)
                    .and_then(|()| gate.revoke_skill(home(), name)),
                (_, None) => {
                    eprintln!("error: no readable skill named `{name}`");
                    return 1;
                }
                (which, Some(skill)) => {
                    let source = match std::fs::read_to_string(&skill.path) {
                        Ok(source) => source,
                        Err(error) => {
                            eprintln!("error: {error}");
                            return 1;
                        }
                    };
                    let root = yi_runtime::skills::trust_root(&cwd, home(), &skill);
                    if which == "skill" {
                        gate.grant_skill(&root, name, &source)
                    } else {
                        gate.revoke_skill(&root, name)
                    }
                }
            };
            match result {
                Ok(()) => {
                    println!("{which} {name}");
                    0
                }
                Err(error) => {
                    eprintln!("error: {error}");
                    1
                }
            }
        }
        "revoke" => match gate.revoke(&root) {
            Ok(()) => {
                println!("revoked trust for {}", root.display());
                0
            }
            Err(error) => {
                eprintln!("error: {error}");
                1
            }
        },
        "" => {
            let sources = yi_runtime::ext::contributions(&root, home());
            if sources.is_empty() {
                println!("{} contributes no instructions or packs", root.display());
                return 0;
            }
            for (source, _) in &sources {
                println!("grant {source}");
            }
            match gate.grant(&root, &sources) {
                Ok(()) => {
                    println!(
                        "{} is trusted; its text reads as configuration until it changes",
                        root.display()
                    );
                    0
                }
                Err(error) => {
                    eprintln!("error: {error}");
                    1
                }
            }
        }
        other => {
            eprintln!("usage: yi trust [list|revoke] (no argument grants the current repository)");
            eprintln!("error: unknown argument {other}");
            2
        }
    }
}
