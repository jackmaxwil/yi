//! `yi lanes`, and the root session's claim and release (D119).

use crate::{Args, Resume, config, effective_cwd, sessions};

pub(crate) fn configured_lanes() -> yi_types::lane::LanesConfig {
    config().lanes.clone().unwrap_or_default()
}

pub(crate) fn lane_slots() -> u8 {
    lane_slots_from(&config())
}

pub(crate) fn lane_slots_from(config: &yi_types::config::UserConfig) -> u8 {
    config
        .lanes
        .as_ref()
        .and_then(|lanes| lanes.slots)
        .unwrap_or(yi_runtime::lane::DEFAULT_SLOTS)
}

fn resume_id(args: &Args) -> Option<String> {
    match &args.resume {
        Resume::Fresh => None,
        Resume::Named(id) => Some(id.clone()),
        Resume::Leaf => sessions::latest_id(&mut crate::session_repo(args)),
    }
}

pub(crate) type Claimed = (
    Option<yi_runtime::lane::Lane>,
    Option<yi_runtime::lane::Pool>,
);

/// Said to an app's chat, which has no flag to work without a lane.
pub(crate) const FIRST_COMMIT: &str = "This project needs a first commit before its chats get their own copy: commit once, then start a new chat";

/// D119: a root session claims a lane unless `--here`, `lanes.enabled: false` (which
/// `--isolation worktree` outranks) or no repository; a full pool interactively asks (D144).
pub(crate) fn claim_lane(
    args: &Args,
    home: &std::path::Path,
    session: Option<&str>,
) -> Result<Claimed, String> {
    use yi_runtime::lane::{LaneError, Pool, land::claim_root};
    let stays = args.here || (!args.worktree && configured_lanes().enabled == Some(false));
    let pool = match Pool::open(home, &effective_cwd(args), lane_slots()) {
        Ok(pool) => pool,
        Err(LaneError::NotARepo(dir)) if args.worktree => {
            let image = args.container.as_ref().map(yi_runtime::node::Image::tag);
            return Err(format!(
                "--isolation {}: {} is in no git repository, so there is no worktree to claim",
                image.as_deref().unwrap_or("worktree"),
                dir.display()
            ));
        }
        Err(LaneError::NotARepo(_)) => return Ok((None, None)),
        Err(LaneError::NoWorkTree(dir)) if !asked(args) => {
            if !stays {
                eprintln!(
                    "note: working in this directory: no lane can be claimed, since {} is not the `.git` folder of a work tree around it",
                    dir.display()
                );
            }
            return Ok((None, None));
        }
        Err(error) => return Err(error.to_string()),
    };
    if stays {
        return Ok((None, Some(pool)));
    }
    let session = session
        .map(str::to_owned)
        .or_else(|| resume_id(args))
        .unwrap_or_else(|| format!("pid-{}", std::process::id()));
    let scope = args.repo_scope(&effective_cwd(args));
    let claimed = match claim_root(&pool, &session, &scope) {
        Ok(claimed) => claimed,
        Err(LaneError::PoolFull { .. }) if interactive() && !args.headless => {
            offer_left_slot(&pool)?;
            claim_root(&pool, &session, &scope).map_err(|error| error.to_string())?
        }
        Err(LaneError::NoCommit(_)) if args.command == "acp" => return Err(FIRST_COMMIT.to_owned()),
        Err(error) => return Err(error.to_string()),
    };
    let (lane, unsynced) = claimed;
    if let Some(notice) = unsynced {
        eprintln!("warning: {notice}");
    }
    Ok((Some(lane), Some(pool)))
}

/// A lane named on the command line, which a repository with no work tree refuses.
fn asked(args: &Args) -> bool {
    args.worktree || args.flags.iter().any(|flag| flag == "lanes")
}

fn interactive() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

/// Asked with no lock held, applied only if the slot still names that session; an
/// unread tree is never offered as lossless, and only a lossless slot is the default.
fn offer_left_slot(pool: &yi_runtime::lane::Pool) -> Result<(), String> {
    use yi_runtime::lane::{Holder, SlotIndex, SlotView, land::lane_line};
    let views = pool.list().map_err(|error| error.to_string())?;
    let left: Vec<(&SlotView, &Holder)> = views
        .iter()
        .filter_map(|view| match view {
            SlotView::Orphan { holder, .. } => Some((view, holder)),
            SlotView::Idle { .. } | SlotView::Held { .. } => None,
        })
        .collect();
    if left.is_empty() {
        return Err("no free lane and nothing left to take; `yi lanes` lists the pool".to_owned());
    }
    eprintln!("no free lane. left behind:");
    for (view, _) in &left {
        eprintln!("  {}", lane_line(view, None));
    }
    let safe = left
        .iter()
        .find(|(_, holder)| holder.tree.is_empty())
        .map(|(view, _)| view.slot());
    let choices: Vec<String> = left
        .iter()
        .map(|(view, _)| view.slot().to_string())
        .collect();
    match safe {
        Some(slot) => eprint!("take {slot}? [Y/n/{}] ", choices.join("/")),
        None => eprint!("take which? [{}/n] ", choices.join("/")),
    }
    let mut answer = String::new();
    std::io::stdin()
        .read_line(&mut answer)
        .map_err(|error| format!("prompt: {error}"))?;
    let chosen = match answer.trim() {
        "" | "y" | "Y" => safe,
        text => text.parse::<SlotIndex>().ok(),
    };
    let Some(slot) = chosen else {
        return Err("no lane taken; `yi lanes` lists the pool".to_owned());
    };
    let (_, holder) = left
        .iter()
        .find(|(view, _)| view.slot() == slot)
        .ok_or_else(|| format!("lane {slot} was not offered"))?;
    let note = pool
        .reap_left_by(slot, &holder.session)
        .map_err(|error| error.to_string())?;
    eprintln!("{note}");
    Ok(())
}

fn placing(reason: String) -> crate::Refused {
    crate::Refused {
        code: 1,
        reason: format!("container: {reason}"),
        class: yi_types::telemetry::ErrorClass::RefusalLane,
    }
}

/// Refused before a lane is claimed: a node whose card lacks `container` places nothing.
pub(crate) fn placeable(args: &Args, home: &std::path::Path) -> Result<(), crate::Refused> {
    let image = args.container.as_ref();
    image.map_or(Ok(()), |image| {
        yi_runtime::node::placeable(home, image).map_err(placing)
    })
}

/// `--isolation container:<image>`: one container over the root's lane, named on its wall.
pub(crate) fn contain(
    args: &Args,
    lane: Option<&yi_runtime::lane::Lane>,
    wall: &mut yi_runtime::Wall,
) -> Result<Option<yi_runtime::node::Container>, crate::Refused> {
    let Some(image) = &args.container else {
        return Ok(None);
    };
    let lane = lane.ok_or_else(|| placing("no lane was claimed to run it over".to_owned()))?;
    let notice = |text: &str| eprintln!("{text}");
    let up = yi_runtime::node::Container::up(image, lane.path(), &notice);
    let marker = yi_runtime::lane::land::container_marker(lane);
    let up = up.and_then(|up| up.marked(marker)).map_err(placing)?;
    (wall.container, wall.image) = (Some(up.name().to_owned()), Some(image.clone()));
    Ok(Some(up))
}

pub(crate) fn release_lane(lane: Option<&yi_runtime::lane::land::LaneHandle>) {
    let _span = yi_types::trace::span("lane.release");
    match lane.map(|lane| lane.release()) {
        Some(Ok(Some(kept))) => eprintln!("{kept}"),
        Some(Err(error)) => eprintln!("warning: lane: {error}"),
        Some(Ok(None)) | None => {}
    }
}

pub(crate) use yi_runtime::lease::SHUTDOWN_GRACE;

/// Every live child is repossessed, then the runtime stops, each bounded by `grace`.
pub(crate) fn end_host(
    runtime: tokio::runtime::Runtime,
    host: &std::sync::Arc<yi_runtime::subagent::SubagentHost>,
    grace: std::time::Duration,
) {
    let _ended = runtime.block_on(async { tokio::time::timeout(grace, host.end()).await });
    runtime.shutdown_timeout(grace);
}

pub(crate) fn run_lanes(args: &Args) -> i32 {
    if args.prompt == "unlock" {
        return match yi_runtime::lane::unlock(&effective_cwd(args)) {
            Ok(text) => {
                println!("{text}");
                0
            }
            Err(error) => {
                eprintln!("error: {error}");
                1
            }
        };
    }
    let pool = match yi_runtime::lane::Pool::open(crate::home(), &effective_cwd(args), lane_slots())
    {
        Ok(pool) => pool,
        Err(yi_runtime::lane::LaneError::NoWorkTree(dir)) => {
            println!(
                "no lanes: {} is not the `.git` folder of a work tree around it",
                dir.display()
            );
            return 0;
        }
        Err(error) => {
            eprintln!("error: {error}");
            return 1;
        }
    };
    let result = match args.prompt.split_once(' ') {
        Some(("reap", slot)) => slot
            .parse::<yi_runtime::lane::SlotIndex>()
            .map_err(|error| format!("reap: {error}"))
            .and_then(|slot| pool.reap(slot).map_err(|error| error.to_string())),
        _ => {
            let ledger = yi_runtime::slash::read_daemon_ledger(&crate::shells::daemon_socket(args));
            pool.list()
                .map(|views| yi_runtime::lane::land::format_lanes(&views, ledger.as_ref()))
                .map_err(|error| error.to_string())
        }
    };
    match result {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(error) => {
            eprintln!("error: {error}");
            1
        }
    }
}
