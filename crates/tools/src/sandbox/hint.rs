//! What a refused contained run says to the model: the hint under a bash call, a check or a
//! kernel cell, and the grant walk's row where the sandbox only grants.

use std::path::Path;

use super::{CONTAINED, Sandbox, SandboxRefusal, exit_zero_note, in_home, sandbox_refusal};

/// The note under a kernel cell the sandbox refused, read off its streams and traceback (a
/// `bash()` job's output too); the kernel has no retry outside, so it promises no question.
pub fn kernel_cell_note(
    sandbox: Option<&Sandbox>,
    cwd: &Path,
    code: &str,
    result: &yi_types::kernel::ExecuteResult,
) -> Option<String> {
    const OS_ERRORS: [&str; 4] = ["PermissionError", "OSError", "gaierror", "URLError"];
    let sandbox = sandbox.filter(|_| Sandbox::available())?;
    // A traceback echoes the cell's source, so only an OS error's own name and text count.
    let error = (result.error.as_ref())
        .filter(|error| OS_ERRORS.contains(&error.ename.as_str()))
        .map(|error| format!("{}: {}", error.ename, error.evalue));
    let raw = format!(
        "{}{}{}",
        result.stdout,
        result.stderr,
        error.unwrap_or_default()
    );
    if result.status == yi_types::kernel::ExecuteStatus::Ok {
        return exit_zero_note(&raw, code);
    }
    let refusal = sandbox_refusal(sandbox, cwd, Some(1), &raw, code)?;
    let what = match &refusal {
        SandboxRefusal::Path(path) => format!("writing `{}`", path.display()),
        SandboxRefusal::Scopes(_) => "this".to_owned(),
    };
    let note = sandbox.scope_hint(&refusal).unwrap_or_else(|| format!(
        "next: the sandbox refused {what} ({CONTAINED}); the kernel and its bash() jobs run inside it and cannot leave it, so do not retry; say what needs the network or that path and ask the user"
    ));
    let walk = walk_row(sandbox, cfg!(target_os = "linux"));
    let read = read_walk_row(sandbox, cfg!(target_os = "linux"));
    Some(
        std::iter::once(note)
            .chain(walk)
            .chain(read)
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// Programs whose whole job is a raw ICMP socket.
const RAW_SOCKET: [&str; 4] = ["ping", "ping6", "traceroute", "traceroute6"];

/// A refused bash call's or check's hint, and the grant walk's row where the sandbox only grants.
pub fn refusal_rows(refusal: Option<&SandboxRefusal>, sandbox: Option<&Sandbox>) -> Vec<String> {
    let walk = sandbox.filter(|_| refusal.is_some());
    let hint = |refusal| {
        (sandbox.and_then(|sandbox| sandbox.scope_hint(refusal)))
            .unwrap_or_else(|| denial_hint(refusal))
    };
    let read = sandbox.and_then(|sandbox| read_walk_row(sandbox, cfg!(target_os = "linux")));
    (refusal.map(hint).into_iter())
        .chain(walk.and_then(|sandbox| walk_row(sandbox, cfg!(target_os = "linux"))))
        .chain(read)
        .collect()
}

/// The read grant walk's `[…]` row, on every result where the profile is applied as grants.
#[must_use]
pub fn read_walk_row(sandbox: &Sandbox, grants_only: bool) -> Option<String> {
    grants_only.then(|| sandbox.read_walk_notice()).flatten()
}

/// The grant walk's `[…]` row, only where the profile is applied as grants (Linux's sandbox).
#[must_use]
pub fn walk_row(sandbox: &Sandbox, grants_only: bool) -> Option<String> {
    grants_only.then(|| sandbox.write_walk_notice()).flatten()
}

pub fn denial_hint(refusal: &SandboxRefusal) -> String {
    match refusal {
        SandboxRefusal::Path(path) => {
            let dir = path.parent().unwrap_or(path);
            let rule = if in_home(dir) {
                "naming a path"
            } else {
                "writing"
            };
            format!(
                "next: the sandbox refused writing `{}` ({CONTAINED}); the next call {rule} under `{}` outside those asks: approving widens that run by that directory, or runs it outside the sandbox where the directory is protected; nobody to answer refuses it",
                path.display(),
                dir.display()
            )
        }
        SandboxRefusal::Scopes(scopes)
            if scopes
                .iter()
                .all(|scope| RAW_SOCKET.contains(&scope.as_str())) =>
        {
            let programs: Vec<String> = scopes.iter().map(|scope| format!("`{scope}`")).collect();
            format!(
                "next: the sandbox refused this: {} sends ICMP, and a contained run may send it only to 127.0.0.1 and ::1 ({CONTAINED}); the next call using it asks, and approving runs that one call outside the sandbox; nobody to answer refuses it",
                programs.join(", ")
            )
        }
        SandboxRefusal::Scopes(scopes) => {
            let needs = if scopes.len() == 1 { "needs" } else { "need" };
            let scopes: Vec<String> = scopes.iter().map(|scope| format!("`{scope}`")).collect();
            format!(
                "next: the sandbox refused this ({CONTAINED}); {} now {needs} permission: the next call using it asks, and approving runs that one call outside the sandbox; nobody to answer refuses it",
                scopes.join(", ")
            )
        }
    }
}
