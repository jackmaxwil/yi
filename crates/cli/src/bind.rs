use yi_runtime::workspace::{self, Checkout};
use yi_types::workspace::{Home, WorkspaceId};
#[cfg(feature = "tui")]
use yi_types::workspace::{WORKSPACES_METHOD, WorkspaceRow, WorkspacesParams, WorkspacesResult};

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

/// Where a console opened here joins: `None` for this machine's daemon, else the host and the
/// path of this workspace's checkout there, as the host's own `_yi/workspaces` names it.
#[cfg(feature = "tui")]
pub(crate) fn remote(
    args: &Args,
    dial: impl Fn(&str) -> Result<yi_console::client::Dial, String>,
) -> Result<Option<(String, String)>, String> {
    let here =
        std::env::current_dir().map_err(|error| format!("the working directory: {error}"))?;
    let yi = crate::home().join(".yi");
    if args.socket.is_some() && args.on.is_none() {
        return Ok(None);
    }
    let Home::Host(host) = workspace::home(args.on.as_deref(), &here, &yi)? else {
        return Ok(None);
    };
    let checkout = Checkout::find(&here);
    let held = checkout.stored()?;
    let mut unbound = held.as_ref().is_none_or(|id| {
        !workspace::read_bindings(&yi).is_ok_and(|bound| bound.0.contains_key(id))
    });
    let link = dial(&host)?;
    let rows = workspaces(&link, &host, WorkspacesParams::default())?;
    if let Some(row) = rows
        .iter()
        .find(|row| Some(&row.workspace) == held.as_ref())
    {
        return Ok(Some((host, row.path.clone())));
    }
    let origin = workspace::origin(checkout.path());
    let twin = rows
        .iter()
        .find(|row| origin.is_some() && row.origin == origin);
    if let (true, Some(row)) = (unbound, twin) {
        let asked = format!(
            "{host} has a checkout of this repository at {} (workspace {}). Bind this checkout to it? [y/N] ",
            row.path, row.workspace
        );
        let (path, id) = (row.path.clone(), row.workspace.clone());
        if yes(&asked) {
            checkout.store(&id)?;
            workspace::bind(&checkout, Home::Host(host.clone()), &yi)?;
            return Ok(Some((host, path)));
        }
        workspace::bind(&checkout, Home::Local, &yi)?;
        unbound = false;
    }
    let Some(path) = args.cwd.clone().filter(|_| args.on.is_some()) else {
        return Err(format!(
            "{host} has no checkout for this workspace; name it once: yi --on {host} --cwd <its path on {host}>"
        ));
    };
    if unbound && yes(&format!("Bind this checkout to {path} on {host}? [y/N] ")) {
        let workspace = checkout.mint()?;
        let record = WorkspaceRow {
            workspace,
            path: path.clone(),
            origin: None,
        };
        workspaces(
            &link,
            &host,
            WorkspacesParams {
                record: Some(record),
            },
        )?;
        workspace::bind(&checkout, Home::Host(host.clone()), &yi)?;
    }
    Ok(Some((host, path)))
}

#[cfg(feature = "tui")]
fn workspaces(
    link: &yi_console::client::Dial,
    host: &str,
    params: WorkspacesParams,
) -> Result<Vec<WorkspaceRow>, String> {
    let params = serde_json::to_value(params).map_err(|error| error.to_string())?;
    let wait = std::time::Duration::from_secs(30);
    use yi_console::client::Unanswered;
    let answer = yi_console::client::ask(link, WORKSPACES_METHOD, params, wait).map_err(|why| match why {
        Unanswered::Refused(why) => format!(
            "{host} did not list its checkouts ({why}); a daemon older than this yi has no {WORKSPACES_METHOD}: ssh {host} yi update"
        ),
        Unanswered::Unreached(why) => format!(
            "{host} is not reachable ({why}), and nothing was started here; yi --on local opens this machine's daemon"
        ),
    })?;
    let listed: WorkspacesResult =
        serde_json::from_value(answer).map_err(|error| error.to_string())?;
    Ok(listed.workspaces)
}

/// One line from stdin; anything but `y` or `yes`, or no line at all, is no.
#[cfg(feature = "tui")]
fn yes(question: &str) -> bool {
    eprint!("{question}");
    let mut answer = String::new();
    let read = std::io::stdin().read_line(&mut answer);
    read.is_ok() && matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}
