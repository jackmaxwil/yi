//! `yi-host`: the release executable under a second name. Run bare under that name it installs
//! itself for this user, starts the daemon as a user service and shows a pairing code.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const WAKE: Duration = Duration::from_secs(20);

/// Invariant: only the bare name installs; `yi-host <words>` is plain yi, since the file is.
pub(crate) fn early() {
    let mut argv = std::env::args_os();
    let name = argv.next().map(PathBuf::from);
    let rest: Vec<OsString> = argv.collect();
    if rest.is_empty() && name.as_deref().and_then(Path::file_name) == Some("yi-host".as_ref()) {
        std::process::exit(install());
    }
    if let [verb, file, rest @ ..] = rest.as_slice()
        && verb == "host"
        && file == "file"
    {
        std::process::exit(match rest {
            [flag, target] if flag == "--for" => report(file_for(&target.to_string_lossy())),
            _ => {
                eprintln!("usage: yi host file --for <target>");
                2
            }
        });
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
    let installed = home.join(".local/bin/yi");
    // Incident: on a new machine `yi serve` could not bind its socket, and launchd its log, with
    // no ~/.yi to hold them.
    let made = std::fs::create_dir_all(home.join(".yi"));
    if let Err(error) = made.and_then(|()| copy_self(&installed)) {
        eprintln!("error: cannot install to {}: {error}", installed.display());
        return 1;
    }
    println!("Installed to {}", installed.display());
    match service(home, &installed) {
        Ok(started) => println!("{started}"),
        Err(why) => match detached(&installed) {
            Ok(()) => println!("Daemon running detached; it stops when you log out ({why})"),
            Err(error) => {
                eprintln!("error: no user service ({why}) and no detached daemon: {error}");
                return 1;
            }
        },
    }
    let socket = home.join(".yi/daemon.sock");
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
macOS quarantines a copy from AirDrop or a browser until the release is notarized: open it once\n\
from Finder with Control-click, Open, or run `xattr -d com.apple.quarantine yi-host`.";

/// `yi host file --for <target>`: the latest release's yi-host for `target`, written to
/// `./yi-host` once its digest and the release key's signature both hold.
fn file_for(target: &str) -> Result<String, String> {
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
    let tag = latest
        .get("tag_name")
        .and_then(serde_json::Value::as_str)
        .ok_or("the release names no version")?;
    let version = tag.strip_prefix('v').unwrap_or(tag);
    let assets: Vec<(&str, &str)> = latest
        .get("assets")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|asset| {
            let name = asset.get("name")?.as_str()?;
            Some((name, asset.get("browser_download_url")?.as_str()?))
        })
        .collect();
    let url = |name: &str| {
        assets
            .iter()
            .find(|(found, _)| *found == name)
            .map(|(_, url)| *url)
    };
    let prefix = format!("yi-host-{version}-");
    let name = format!("{prefix}{target}");
    let found = (
        url(&name),
        url(&format!("{name}.sha256")),
        url(&format!("{name}.sig")),
    );
    let (Some(file), Some(digest), Some(signature)) = found else {
        let carried: Vec<&str> = assets
            .iter()
            .filter_map(|(found, _)| found.strip_prefix(&prefix))
            .filter(|target| !target.contains('.'))
            .collect();
        return Err(format!(
            "release {version} has no signed yi-host for {target}; it has one for: {}",
            if carried.is_empty() {
                "none".to_owned()
            } else {
                carried.join(", ")
            }
        ));
    };
    let file = get(file)?;
    let want = super::digest_hex(&get(digest)?)?;
    if !yi_runtime::tarball::sha256_hex(&file).eq_ignore_ascii_case(&want) {
        return Err(format!("{name} does not match its digest"));
    }
    super::verify_signature(home, &file, &get(signature)?, signers)?;
    super::write_exec(dest, &file)?;
    Ok(format!(
        "Wrote {} (yi {version} for {target}), checked against its digest and the release key.\n{TRAVEL}",
        dest.display()
    ))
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
    reason = "yi-host runs launchctl or systemctl once, as the user, to register its own service"
)]
fn run(program: &str, args: &[&str]) -> Result<(), String> {
    let output = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("{program}: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    Err(format!(
        "`{program} {}` failed: {}",
        args.join(" "),
        said.trim()
    ))
}

#[cfg(target_os = "macos")]
fn service(home: &Path, yi: &Path) -> Result<String, String> {
    use std::os::unix::fs::MetadataExt;
    const LABEL: &str = "dev.yi.daemon";
    let escape = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let plist = home.join(format!("Library/LaunchAgents/{LABEL}.plist"));
    let log = home.join(".yi/daemon.log");
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\"><dict>\n\
<key>Label</key><string>{LABEL}</string>\n\
<key>ProgramArguments</key><array><string>{yi}</string><string>serve</string><string>--relay</string></array>\n\
<key>RunAtLoad</key><true/>\n\
<key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>\n\
<key>StandardErrorPath</key><string>{log}</string>\n\
<key>EnvironmentVariables</key><dict><key>PATH</key><string>{path}</string></dict>\n\
</dict></plist>\n",
        yi = escape(&yi.to_string_lossy()),
        log = escape(&log.to_string_lossy()),
        path = escape(&std::env::var("PATH").unwrap_or_default()),
    );
    let uid = std::fs::metadata(home)
        .map_err(|error| error.to_string())?
        .uid();
    let domain = format!("gui/{uid}");
    write(&plist, &body)?;
    let _absent = run("launchctl", &["bootout", &format!("{domain}/{LABEL}")]);
    run(
        "launchctl",
        &["bootstrap", &domain, &plist.to_string_lossy()],
    )?;
    Ok(format!(
        "Daemon running as a launchd agent ({})",
        plist.display()
    ))
}

#[cfg(not(target_os = "macos"))]
fn service(home: &Path, yi: &Path) -> Result<String, String> {
    let unit = home.join(".config/systemd/user/yi.service");
    let body = format!(
        "[Unit]\nDescription=Yi daemon\n\n[Service]\nExecStart=\"{}\" serve --relay\nRestart=on-failure\n\n[Install]\nWantedBy=default.target\n",
        yi.display()
    );
    write(&unit, &body)?;
    run("systemctl", &["--user", "daemon-reload"])?;
    run("systemctl", &["--user", "enable", "--now", "yi.service"])?;
    let user = std::env::var("USER").unwrap_or_default();
    let lingers = Path::new("/var/lib/systemd/linger").join(&user).exists();
    let ends = if lingers {
        ""
    } else {
        "; lingering is off, so it stops when you log out and starts at your next login \
         (`loginctl enable-linger` keeps it running; it may need an administrator)"
    };
    Ok(format!(
        "Daemon running as a systemd user unit ({}){ends}",
        unit.display()
    ))
}

fn write(path: &Path, body: &str) -> Result<(), String> {
    let dir = path.parent().ok_or("no parent directory")?;
    std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    std::fs::write(path, body).map_err(|error| format!("{}: {error}", path.display()))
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
            said.contains("chmod +x yi-host") && said.contains("com.apple.quarantine"),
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
            "release 1.2.3 has no signed yi-host for riscv64gc-unknown-linux-gnu; it has one for: {TARGET}"
        );
        assert_eq!(fetched, Err(want));
        Ok(())
    }
}
