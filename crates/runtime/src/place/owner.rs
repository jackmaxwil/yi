//! Which Yi a box on the disk belongs to, and the end of those whose Yi is gone.

use std::path::Path;

use super::{Program, remote_in, teardown, valid_name};

/// This host, for what is named after it and outlives it: its row's name, or its number where no
/// row can be written.
pub(super) fn host(home: &Path) -> String {
    yi_tools::runs::host(home).unwrap_or_else(|| std::process::id().to_string())
}

/// Whether the host that [`host`] named, or an older Yi by its number alone, is there.
pub(super) fn host_lives(home: &Path, host: &str) -> bool {
    match host.parse() {
        Ok(pid) => crate::local::alive(pid),
        Err(_) => yi_tools::runs::host_lives(home, host),
    }
}

/// Whose `.yi/place` a box's folder is in.
fn home_of(dir: &Path) -> &Path {
    dir.ancestors().nth(3).unwrap_or(dir)
}

/// Whether the host that started the box of `dir` is there.
pub(super) fn owned(dir: &Path) -> bool {
    let read = |file: &str| std::fs::read_to_string(dir.join(file)).ok();
    read("owner.pid")
        .map(|pid| read("owner.run").unwrap_or(pid))
        .is_some_and(|host| host_lives(home_of(dir), host.trim()))
}

/// The boxes this process keeps, running or stopped for an unloaded session: its end removes them.
pub fn held(home: &Path) -> Vec<String> {
    let own = std::process::id().to_string();
    let all = std::fs::read_dir(home.join(".yi").join("place"));
    let dirs = (all.into_iter().flatten().flatten()).map(|entry| entry.path());
    dirs.filter(|dir| {
        owned(dir) && std::fs::read_to_string(dir.join("owner.pid")).is_ok_and(|pid| pid == own)
    })
    .map(|dir| std::fs::read_to_string(dir.join("name")).unwrap_or_else(|_| super::text(&dir)))
    .collect()
}

/// The program that `serve.pid` names, while it runs.
pub(super) fn serve_in(dir: &Path) -> Option<u32> {
    let said = std::fs::read_to_string(dir.join("serve.pid")).ok()?;
    let serve = yi_tools::Program::said(&said).filter(yi_tools::Program::runs)?;
    Some(serve.pid())
}

pub(super) fn note_serve(dir: &Path, pid: u32) {
    if let Some(serve) = yi_tools::Program::of(pid) {
        let _only_a_sweep_reads_it = std::fs::write(dir.join("serve.pid"), serve.to_string());
    }
}

/// Names the box of `dir` and its host. Invariant: the host first, as a sweep that meets a name
/// and no host takes the box for one a dead host left. An older Yi reads only the number.
pub(super) fn own(dir: &Path, name: &str) -> Result<(), String> {
    let write = |file: &str, text: &str| {
        let at = dir.join(file);
        std::fs::write(&at, text).map_err(|error| format!("{}: {error}", at.display()))
    };
    write("owner.run", &host(home_of(dir)))?;
    write("owner.pid", &std::process::id().to_string())?;
    write("name", name)
}

/// Ends the boxes that hosts which are gone left, and says which.
pub(crate) fn sweep(program: &Program, home: &Path) -> Vec<String> {
    let root = home.join(".yi").join("place");
    let mut ended = Vec::new();
    for entry in std::fs::read_dir(&root).into_iter().flatten().flatten() {
        let dir = entry.path();
        let name = std::fs::read_to_string(dir.join("name")).unwrap_or_default();
        let name = name.trim();
        if !valid_name(name) || owned(&dir) {
            continue;
        }
        let serve = serve_in(&dir);
        if teardown(program, home, &dir, name, serve, remote_in(&dir).as_ref()) {
            ended.push(format!("box {name}"));
        }
    }
    ended.extend(super::lane::sweep_checks(program, home, &root));
    ended
}
