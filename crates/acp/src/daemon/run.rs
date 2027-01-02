//! The daemon's main loop, from its claim on the socket to its end.

use std::collections::{HashMap, HashSet};
use std::process::Stdio;
use std::time::Duration;

use tokio::sync::mpsc;
use yi_runtime::kernel::lifecycle::host_short;
use yi_runtime::slash::daemon_ledger_path;
use yi_runtime::stop::{HANGUP, Stop};
use yi_types::acp::DaemonLedger;

use super::sole::Sole;
use super::{
    DaemonOptions, Input, Supervisor, blank, feed, handover, idle, load_ledger, peer, ps, pty,
    push, record_invocation, spawn_ledger_writer, stopped_marker,
};

/// The sweep keeps its own hour; an idle server only has to ask.
const SWEEP_ASKED_EVERY: Duration = Duration::from_secs(600);
const REAPED_EVERY: Duration = Duration::from_secs(3600);

#[expect(
    clippy::disallowed_methods,
    reason = "the daemon is the one place the CLI forks itself; the console only connects"
)]
pub fn spawn_detached(socket: &std::path::Path, worker_args: &[String]) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    std::process::Command::new(std::env::current_exe()?)
        .arg("serve")
        .arg("--socket")
        .arg(socket)
        .args(worker_args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(drop)
}

pub fn run_daemon(options: DaemonOptions, runtime: tokio::runtime::Runtime) -> i32 {
    let mut stop = Stop::server();
    let stays = (!options.adopt).then(idle::Stays::now).flatten();
    let socket = options.socket.clone();
    let (code, over_to) = runtime.block_on(serve(options, &mut stop, stays));
    // Incident: the watcher kept the daemon's tasks, so it took the phone's line at the relay from
    // the daemon that serves now, and nobody here read what came over it.
    runtime.shutdown_background();
    if stays != Some(idle::Stays::Service) || !over_to {
        return code;
    }
    let watching = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    match watching {
        Ok(runtime) => runtime.block_on(idle::watch(&socket, &mut stop, idle::UNANSWERED)),
        Err(error) => {
            eprintln!("error: nothing here can watch the daemon that serves: {error}");
            1
        }
    }
}

/// The exit code, and whether another daemon serves the socket now.
async fn serve(options: DaemonOptions, stop: &mut Stop, stays: Option<idle::Stays>) -> (i32, bool) {
    let claimed = match options.adopt {
        true => handover::inherited().map(|fd| Some((fd, Sole::succeed(&options.socket)))),
        false => Sole::claim(&options.socket, || stop.asked().is_none()),
    };
    let (listener, sole) = match claimed {
        Ok(Some(claimed)) => claimed,
        Ok(None) => {
            eprintln!("daemon already running at {}", options.socket.display());
            return (0, true);
        }
        Err(error) => {
            eprintln!("{error}");
            return (i32::from(stop.asked().is_none()), false);
        }
    };
    let _stopped = std::fs::remove_file(stopped_marker(&options.socket));
    // What a keychain refused one chat stays refused for all of this server's, one by one.
    let _refusals = yi_runtime::secret::running(&options.home);
    let _recorded = record_invocation(&options.socket, &options.worker_args);
    let (input_tx, mut input_rx) = mpsc::unbounded_channel::<Input>();
    let (ledger, ledger_writer) = spawn_ledger_writer(daemon_ledger_path(&options.socket));
    let adopt = options.adopt;
    let idle = idle::Idle {
        stays,
        ..idle::Idle::default()
    };
    let mut supervisor = supervisor(options, ledger, idle, &input_tx);
    supervisor.swap.stop = Some(stop.clone());
    let (mut first, asked) = (stop.clone(), input_tx.clone());
    drop(tokio::spawn(async move {
        let _asked_to_stop = first.next().await;
        let _ = asked.send(Input::Shutdown);
    }));
    supervisor
        .swap
        .image
        .pin(&supervisor.options.socket, !adopt);
    let mut served = handover::Served::new(listener, ledger_writer);
    supervisor.peers = peer::Peers::start(&supervisor.options, &served.next_client, &input_tx);
    if !handover::adopt(&mut supervisor, &mut input_rx, adopt).await {
        return (1, false);
    }
    if let Err(error) = served.accept(input_tx.clone()) {
        eprintln!(
            "error: cannot accept on {}: {error}",
            supervisor.options.socket.display()
        );
        return (1, false);
    }
    let (mut handed_over, mut drop_workers) = (false, false);
    let mut sweep = tokio::time::interval(SWEEP_ASKED_EVERY);
    sweep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut reap = tokio::time::interval(REAPED_EVERY);
    reap.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut idle = tokio::time::interval(idle::every());
    idle.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let event = tokio::select! {
            event = input_rx.recv() => event,
            _ = sweep.tick() => {
                let home = &supervisor.options.home;
                drop(yi_runtime::retention::sweep_home_hourly(home));
                continue;
            }
            _ = reap.tick() => {
                let home = supervisor.options.home.clone();
                let reap = move || crate::swap::told(&yi_runtime::runs::reap(&home));
                let _the_next_look_tries = std::thread::Builder::new().spawn(reap);
                continue;
            }
            _ = idle.tick() => {
                supervisor.ask_idle(host_short()).await;
                let left =
                    idle::leave(&mut supervisor, &mut input_rx, &mut served, &sole, || {});
                match left.await {
                    Ok(false) => continue,
                    Ok(true) => break,
                    Err(error) => {
                        eprintln!("error: cannot accept again: {error}");
                        served.lost = true;
                        break;
                    }
                }
            }
        };
        let Some(event) = event else { break };
        match event {
            Input::Upgrade(trigger) => {
                let upgrade =
                    handover::upgrade(&mut supervisor, &mut input_rx, &mut served, trigger);
                if upgrade.await {
                    handed_over = true;
                    break;
                }
            }
            Input::Shutdown => break,
            Input::ShutdownNow => {
                drop_workers = true;
                break;
            }
            event => supervisor.step(event).await,
        }
    }
    // Invariant: a service manager starts again what failed, and only that.
    let lost = served.lost && stop.asked().is_none();
    let code = end(supervisor, served, sole, stop, handed_over, drop_workers).await;
    (code.max(i32::from(lost)), handed_over)
}

fn supervisor(
    options: DaemonOptions,
    ledger: std::sync::mpsc::Sender<DaemonLedger>,
    idle: idle::Idle,
    input: &mpsc::UnboundedSender<Input>,
) -> Supervisor {
    Supervisor {
        sessions: load_ledger(&options.socket),
        woken: HashSet::new(),
        cwd_from_disk: HashMap::new(),
        options,
        ledger,
        workers: HashMap::new(),
        clients: HashMap::new(),
        origins: HashMap::new(),
        requests: HashMap::new(),
        worker_requests: HashMap::new(),
        lenders: HashMap::new(),
        parked: HashMap::new(),
        settings_tail: None,
        next_request: 0,
        swap: crate::swap::Swaps::default(),
        peers: None,
        shared: feed::Shared::default(),
        pushes: push::Pushes::default(),
        terminals: pty::Terminals::default(),
        blank: blank::Seen::default(),
        lsp_permits: yi_lsp::admission::Permits::default(),
        idle,
        input: input.clone(),
    }
}

/// Ends what the daemon runs and lets go of its socket, its lock last.
async fn end(
    mut supervisor: Supervisor,
    served: handover::Served,
    sole: Sole,
    stop: &mut Stop,
    handed_over: bool,
    drop_workers: bool,
) -> i32 {
    if stop.asked().is_some() {
        // Invariant: a terminal that closed asked nobody to stop, so a client may start it again.
        if stop.next().await != HANGUP && !handed_over {
            let _ = std::fs::write(stopped_marker(&supervisor.options.socket), b"");
        }
    }
    // Invariant: the path goes before anything is saved, so whoever connects from here on
    // starts a daemon, and that one waits for this one's lock. After a handover it is not ours.
    let writer = served.close((!handed_over).then_some(&sole));
    supervisor.peers = None;
    supervisor.clients.clear();
    let ending = std::time::Instant::now();
    let shells = supervisor.terminals.hang_up();
    let leaving = std::mem::take(&mut supervisor.idle.leaving);
    let workers = supervisor.workers.drain().map(|(_, worker)| worker.child);
    let workers = workers.chain(leaving.into_iter().map(|(child, ..)| child));
    let settle = ps::settle(handed_over, drop_workers);
    let code = crate::stop::settle(workers.collect(), settle, stop).await;
    for shell in shells {
        let left = yi_runtime::stop::SETTLE.saturating_sub(ending.elapsed());
        yi_runtime::stop::join_within(shell, left);
    }
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    if !handed_over {
        // Bounded, as one on another host is asked for over ssh; any Yi that starts tries again.
        let (home, (done, wait)) = (supervisor.options.home.clone(), std::sync::mpsc::channel());
        let _any_yi_that_starts_tries = std::thread::Builder::new().spawn(move || {
            crate::swap::told(&yi_runtime::runs::reap(&home));
            let _left_waiting = done.send(());
        });
        let _in_time = wait.recv_timeout(std::time::Duration::from_secs(5));
    }
    supervisor.swap.image.unpin();
    drop(supervisor);
    if let Some(writer) = writer {
        let _flushed = writer.join();
    }
    drop(sole);
    code
}
