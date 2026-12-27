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
        std::process::exit(install());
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

fn install() -> i32 {
    let home = crate::home();
    // `early` runs before the one config load, which would also offer a new machine the setup page.
    crate::user_config::reload_config();
    let installed = home.join(".local/bin/yi");
    // Incident: on a new machine `yi serve` could not bind its socket with no ~/.yi to hold it.
    let made = std::fs::create_dir_all(home.join(".yi"));
    if let Err(error) = made.and_then(|()| copy_self(&installed)) {
        eprintln!("error: cannot install to {}: {error}", installed.display());
        return 1;
    }
    println!("Installed to {}", installed.display());
    let socket = home.join(".yi/daemon.sock");
    match crate::host::restart_here(&socket) {
        Ok(state) => println!("Daemon {state}"),
        Err(why) if crate::ps::reachable(&socket) => {
            eprintln!("error: {why}");
            return 1;
        }
        Err(why) => match detached(&installed) {
            Ok(()) => println!("Daemon running detached; it stops when you log out ({why})"),
            Err(error) => {
                eprintln!("error: no user service ({why}) and no detached daemon: {error}");
                return 1;
            }
        },
    }
    print!("{}", reach(&crate::shells::hosts::relay_url()));
    let shown = woken(&socket).and_then(|row| {
        println!("relay: {row}\n");
        crate::shells::hosts::code_at(&socket)
    });
    report(shown)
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
    super::write_exec(dest, &file)?;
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

/// Invariant: the copy lands by rename, so a daemon running the old file keeps its inode.
fn copy_self(to: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let me = std::env::current_exe()?;
    if std::fs::canonicalize(&me).ok() == std::fs::canonicalize(to).ok() {
        return Ok(());
    }
    let dir = to.parent().ok_or(std::io::ErrorKind::NotFound)?;
    std::fs::create_dir_all(dir)?;
    let staging = dir.join(format!(".yi.{}", std::process::id()));
    std::fs::copy(&me, &staging)?;
    std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o755))?;
    std::fs::rename(&staging, to)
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
