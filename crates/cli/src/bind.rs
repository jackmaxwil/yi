use yi_runtime::workspace::{self, Checkout};
use yi_types::workspace::{Home, WorkspaceId};

use crate::Args;

const USAGE: &str = "usage: yi bind [HOST|local] [WORKSPACE-ID] | yi bind --show";

/// `yi bind`: name the machine this checkout's sessions live on, or show it.
pub(crate) fn run(args: &Args) -> i32 {
    let checkout = Checkout::find(&crate::effective_cwd(args));
    let yi = crate::home().join(".yi");
    let words: Vec<&str> = args.prompt.split_whitespace().collect();
    let showing = args.flags.iter().any(|flag| flag == "show");
    let done = match (showing, words.as_slice()) {
        (_, []) => show(&checkout, &yi),
        (false, [home]) => bind(&checkout, home, None, &yi),
        (false, [home, id]) => match WorkspaceId::parse(id) {
            Some(id) => bind(&checkout, home, Some(id), &yi),
            None => Err(format!(
                "{id} is not a workspace id ({} lowercase hex characters, as `yi bind --show` prints)",
                WorkspaceId::HEX_LEN
            )),
        },
        _ => Err(USAGE.to_owned()),
    };
    match done {
        Ok(text) => {
            print!("{text}");
            0
        }
        Err(why) => {
            eprintln!("error: {why}");
            2
        }
    }
}

fn bind(
    checkout: &Checkout,
    home: &str,
    adopt: Option<WorkspaceId>,
    yi: &std::path::Path,
) -> Result<String, String> {
    let home = Home::from(home.to_owned());
    if let Home::Host(name) = &home
        && !host_name(name)
    {
        return Err(format!(
            "{name} is not a host name (letters, digits, '.', '-', '_'); {USAGE}"
        ));
    }
    let mut out = String::new();
    if let Some(id) = adopt {
        if let Some(old) = checkout.stored()?.filter(|old| *old != id) {
            out.push_str(&format!("workspace {old} replaced by {id}\n"));
        }
        checkout.store(&id)?;
    }
    let id = workspace::bind(checkout, home.clone(), yi)?;
    let path = checkout.path().display();
    out.push_str(&match home {
        Home::Local => format!(
            "{path} (workspace {id}) lives on this machine\nto join it from another: yi bind <this host's name> {id}\n"
        ),
        Home::Host(name) => format!(
            "{path} (workspace {id}) lives on {name}\non {name}, in its checkout: yi bind local {id}\n"
        ),
    });
    Ok(out)
}

/// Invariant: the name reaches ssh as one destination word: no slash, no space, no leading dash.
fn host_name(name: &str) -> bool {
    !name.starts_with('-')
        && !name.is_empty()
        && (name.chars()).all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

fn show(checkout: &Checkout, yi: &std::path::Path) -> Result<String, String> {
    let path = checkout.path().display();
    let Some(id) = checkout.stored()? else {
        return Ok(format!(
            "{path} has no workspace id and joins this machine's daemon\nto give it a home: yi bind HOST, or yi bind local\n"
        ));
    };
    let home = workspace::read_bindings(yi)?.0.remove(&id);
    let here = workspace::read_workspaces(yi)?.0.remove(&id);
    let mut out = format!("workspace {id}\n");
    out.push_str(&match home {
        Some(home) => format!("home: {home}\n"),
        None => "home: none bound, so this machine's daemon\n".to_owned(),
    });
    out.push_str(&match here {
        Some(checkout) => format!("this machine's checkout: {checkout}\n"),
        None => "this machine's daemon has no checkout for it\n".to_owned(),
    });
    Ok(out)
}
