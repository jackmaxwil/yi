//! `yi-host`: the release executable under a second name. Run bare under that name it installs
//! itself for this user, starts the daemon as a user service and shows a pairing code.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const WAKE: Duration = Duration::from_secs(20);

/// Invariant: only the bare name installs; `yi-host <words>` is plain yi, since the file is. The
/// release page's download is named `yi-host-<version>-<target>`, so the name's start decides.
pub(crate) fn early() {
    let mut argv = std::env::args_os();
    let name = argv.next().map(PathBuf::from);
    let named = name.as_deref().and_then(Path::file_name);
    if named.is_some_and(|name| name.to_string_lossy().starts_with("yi-host"))
        && argv.next().is_none()
    {
        std::process::exit(report(install()));
    }
}

fn report(done: Result<String, String>) -> i32 {
    match done {
        Ok(said) => {
            println!("{said}");
            0
        }
        Err(error) => {
            eprintln!("error: {error}");
            1
        }
    }
}

fn install() -> Result<String, String> {
    let home = super::absolute_home()?;
    // `early` runs before the one config load, which would also offer a new machine the setup page.
    crate::user_config::reload_config();
    let socket = home.join(".yi/daemon.sock");
    let busy = running(&socket);
    if !busy.is_empty() {
        return Err(format!(
            "nothing was changed: installing restarts the daemon, which would cut the turn running in {}; \
             run yi-host again once it is done, or end it with `yi kill --turn <session>`",
            busy.join(" and in ")
        ));
    }
    let installed = home.join(".local/bin/yi");
    // Incident: on a new machine `yi serve` could not bind its socket with no ~/.yi to hold it.
    let landed = std::fs::create_dir_all(home.join(".yi"))
        .map_err(|error| error.to_string())
        .and_then(|()| copy_self(&installed))
        .map_err(|error| format!("cannot install to {}: {error}", installed.display()))?;
    println!("{landed}");
    match crate::host::restart_here(&socket) {
        Ok(state) => println!("Daemon {state}"),
        Err(why) if crate::ps::reachable(&socket) => return Err(why),
        Err(why) => {
            detached(&installed).map_err(|error| {
                format!("no user service ({why}) and no detached daemon: {error}")
            })?;
            println!("Daemon running detached; it stops when you log out ({why})");
        }
    }
    print!("{}", reach(&crate::shells::hosts::relay_url()));
    println!("relay: {}\n", woken(&socket)?);
    crate::shells::hosts::code_at(&socket)
}

/// The sessions with a turn running in the daemon at `socket`; none when it does not answer.
fn running(socket: &Path) -> Vec<String> {
    let inventory = crate::ps::query(socket, crate::ps::ANSWER).unwrap_or_default();
    let sessions = inventory.get("sessions").and_then(|rows| rows.as_array());
    (sessions.into_iter().flatten())
        .filter(|row| row.get("running").and_then(serde_json::Value::as_bool) == Some(true))
        .map(crate::kill::describe)
        .collect()
}

/// The daemon's relay row once it answers and has tried the relay, waiting up to [`WAKE`].
fn woken(socket: &Path) -> Result<String, String> {
    let deadline = Instant::now()
        .checked_add(WAKE)
        .unwrap_or_else(Instant::now);
    loop {
        let row = crate::shells::hosts::relay_row(socket);
        match row {
            Ok(row) if !row.starts_with("connecting to") => return Ok(row),
            _ if Instant::now() > deadline => {
                return Err(format!(
                    "the daemon did not answer on {} within {} s: {}",
                    socket.display(),
                    WAKE.as_secs(),
                    row.unwrap_or_else(|error| error)
                ));
            }
            _ => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

const TRAVEL: &str = "Move it by AirDrop, a USB stick or a download, then run ./yi-host on the new machine.\n\
Many email services refuse an executable: zip it first, or use another way.\n\
A copy that lost its executable bit (some USB sticks, uploads to Linux) runs after `chmod +x yi-host`.\n\
macOS checks a copy from AirDrop or a browser with Apple on its first run, so that run needs the internet.\n";

/// Where the relay at `url` can be reached from, when it is the built-in one: a `.lan` name.
fn reach(url: &str) -> String {
    if url != yi_acp::relay::DEFAULT {
        return String::new();
    }
    format!(
        "The built-in relay, {url}, answers only on the home network. To pair from another network,\n\
         set `relay.url` to a relay both machines reach, in ~/.yi/config.json on each, then run yi-host.\n"
    )
}

/// `yi host file --for <target>`: the latest release's yi-host for `target`, written to
/// `./yi-host` once its digest and the release key's signature both hold.
pub(crate) fn file_for(target: &str) -> Result<String, String> {
    let home = super::absolute_home()?;
    let here = std::env::current_dir().map_err(|error| format!("current dir: {error}"))?;
    fetch_host(
        &home,
        &here.join("yi-host"),
        target,
        super::SIGNERS,
        &super::http_get,
    )
}

fn fetch_host<F>(
    home: &Path,
    dest: &Path,
    target: &str,
    signers: &str,
    get: &F,
) -> Result<String, String>
where
    F: Fn(&str) -> Result<Vec<u8>, String>,
{
    let latest: serde_json::Value =
        serde_json::from_slice(&get(super::LATEST)?).map_err(|error| error.to_string())?;
    let release = super::release_asset(&latest, "yi-host", target, "")
        .map_err(|why| format!("{why}; it has yi-host for: {}", carried(&latest)))?;
    let file = super::fetched(&release, get, home, signers)?;
    land(dest, &file)?;
    Ok(format!(
        "Wrote {} (yi {} for {target}), checked against its digest and the release key.\n{TRAVEL}{}",
        dest.display(),
        release.version,
        reach(yi_acp::relay::DEFAULT).trim_end()
    ))
}

/// The targets a release signed a yi-host for.
fn carried(latest: &serde_json::Value) -> String {
    let assets = latest.get("assets").and_then(serde_json::Value::as_array);
    let targets: Vec<&str> = (assets.into_iter().flatten())
        .filter_map(|asset| {
            let name = asset.get("name")?.as_str()?;
            let signed = name.strip_prefix("yi-host-")?.strip_suffix(".sig")?;
            Some(signed.split_once('-')?.1)
        })
        .collect();
    match targets.as_slice() {
        [] => "no machine".to_owned(),
        targets => targets.join(", "),
    }
}

/// Installs this file at `to`, unless a newer yi is there: a yi-host on a USB stick goes stale.
fn copy_self(to: &Path) -> Result<String, String> {
    let mine = env!("ARCHITECTURE_VERSION");
    let said = yi_runtime::image::version(to).unwrap_or_default();
    let there = said.strip_prefix("yi ").unwrap_or_default();
    if super::older(mine, there) == Ok(true) {
        return Ok(format!(
            "Kept yi {there} at {}: this yi-host is older ({mine})",
            to.display()
        ));
    }
    let me = std::env::current_exe().map_err(|error| error.to_string())?;
    if std::fs::canonicalize(&me).ok() != std::fs::canonicalize(to).ok() {
        let dir = to.parent().ok_or("it has no folder")?;
        std::fs::create_dir_all(dir).map_err(super::io(dir))?;
        land(to, &std::fs::read(&me).map_err(super::io(&me))?)?;
    }
    Ok(format!("Installed yi {mine} to {}", to.display()))
}

/// Invariant: a file lands whole, by rename, so a daemon running the old one keeps its inode.
/// It is written, not copied: macOS copies the download's quarantine mark with a file.
fn land(to: &Path, bytes: &[u8]) -> Result<(), String> {
    let staging = to.with_file_name(format!(".yi.{}", std::process::id()));
    super::write_exec(&staging, bytes)
        .and_then(|()| std::fs::rename(&staging, to).map_err(super::io(to)))
        .inspect_err(|_| drop(std::fs::remove_file(&staging)))
}

#[expect(
    clippy::disallowed_methods,
    reason = "with no service manager yi-host starts the daemon itself, as the console does"
)]
fn detached(yi: &Path) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    std::process::Command::new(yi)
        .args(["serve", "--relay"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::scratch::Scratch;

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    const TARGET: &str = "x86_64-unknown-linux-musl";

    /// A release key made and used with ssh-keygen, as scripts/sign.sh signs a release.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test signs with ssh-keygen -Y sign, the command scripts/sign.sh runs"
    )]
    fn signed(dir: &Path, file: &[u8]) -> Result<(String, Vec<u8>), Box<dyn std::error::Error>> {
        let key = dir.join("key");
        if !key.exists() {
            let made = std::process::Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-f"])
                .arg(&key)
                .status()?;
            assert!(made.success(), "ssh-keygen made no key");
        }
        let blob = dir.join("blob");
        std::fs::write(&blob, file)?;
        let _ = std::fs::remove_file(dir.join("blob.sig"));
        let sign = ["-Y", "sign", "-n", "yi-release", "-f"];
        let done = std::process::Command::new("ssh-keygen")
            .env_remove("SSH_AUTH_SOCK")
            .args(sign)
            .arg(&key)
            .arg(&blob)
            .output()?;
        assert!(
            done.status.success(),
            "{}",
            String::from_utf8_lossy(&done.stderr)
        );
        let public = std::fs::read_to_string(dir.join("key.pub"))?;
        Ok((
            format!("test-release {}", public.trim()),
            std::fs::read(dir.join("blob.sig"))?,
        ))
    }

    /// A release listing one yi-host for [`TARGET`], served from memory, fetched for `target`.
    fn fetch(
        dir: &Path,
        served: (&[u8], &[u8], &[u8]),
        signers: &str,
        target: &str,
    ) -> Result<String, String> {
        let (file, digested, signature) = served;
        let name = format!("yi-host-1.2.3-{TARGET}");
        let digest = format!("{}  {name}\n", yi_runtime::tarball::sha256_hex(digested));
        let assets = [
            (name.clone(), file.to_vec()),
            (format!("{name}.sha256"), digest.into_bytes()),
            (format!("{name}.sig"), signature.to_vec()),
        ];
        let listed: Vec<serde_json::Value> = assets
            .iter()
            .map(|(name, _)| serde_json::json!({"name": name, "browser_download_url": format!("https://forge.test/{name}")}))
            .collect();
        let latest = serde_json::json!({"tag_name": "v1.2.3", "assets": listed}).to_string();
        let get = |url: &str| -> Result<Vec<u8>, String> {
            if url == super::super::LATEST {
                return Ok(latest.clone().into_bytes());
            }
            let found = assets
                .iter()
                .find(|(name, _)| url == format!("https://forge.test/{name}"));
            found
                .map(|(_, bytes)| bytes.clone())
                .ok_or(format!("404 {url}"))
        };
        fetch_host(dir, &dir.join("yi-host"), target, signers, &get)
    }

    #[test]
    fn the_host_file_written_is_the_signed_release_byte_for_byte_and_executable() -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        let scratch = Scratch::new("yi-host-file")?;
        let release = b"\x7fELF the release executable".as_slice();
        let (signers, signature) = signed(&scratch, release)?;
        let said = fetch(&scratch, (release, release, &signature), &signers, TARGET)?;
        let dest = scratch.join("yi-host");
        assert_eq!(std::fs::read(&dest)?, release);
        assert_eq!(
            std::fs::metadata(&dest)?.permissions().mode() & 0o777,
            0o755
        );
        assert!(
            said.contains("chmod +x yi-host") && said.contains("only on the home network"),
            "{said}"
        );
        Ok(())
    }

    #[test]
    fn a_host_file_swapped_with_its_digest_is_refused_by_the_release_key() -> TestResult {
        let scratch = Scratch::new("yi-host-swap")?;
        let (release, swapped) = (b"the release".as_slice(), b"not the release".as_slice());
        let (signers, signature) = signed(&scratch, release)?;
        let fetched = fetch(&scratch, (swapped, swapped, &signature), &signers, TARGET);
        assert_eq!(
            fetched,
            Err("the release signature does not verify".to_owned())
        );
        assert!(
            !scratch.join("yi-host").exists(),
            "a refused file was written"
        );
        Ok(())
    }

    #[test]
    fn a_target_the_release_lacks_is_refused_with_the_targets_it_has() -> TestResult {
        let scratch = Scratch::new("yi-host-target")?;
        let fetched = fetch(
            &scratch,
            (b"x", b"x", b"sig"),
            "",
            "riscv64gc-unknown-linux-gnu",
        );
        let want = format!(
            "the release has no yi-host-1.2.3-riscv64gc-unknown-linux-gnu; it has yi-host for: {TARGET}"
        );
        assert_eq!(fetched, Err(want));
        Ok(())
    }
}
