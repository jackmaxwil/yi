use std::path::Path;

use yi_runtime::tarball;

use super::Apply;

const APP: &str = "Yi Desktop.app";
const EXE: &str = "Contents/MacOS/yi-desktop";

/// Yi Desktop is updated only where `just install` in `desktop/` puts it, `~/Applications`.
pub(super) fn run<F, R>(job: &Apply<'_, F>, running: &R)
where
    F: Fn(&str) -> Result<Vec<u8>, String>,
    R: Fn(&Path) -> Result<bool, String>,
{
    match update(job, running) {
        Ok(None) => {}
        Ok(Some(line)) => println!("{line}"),
        Err(error) => eprintln!("error: Yi Desktop: {error}"),
    }
}

fn update<F, R>(job: &Apply<'_, F>, running: &R) -> Result<Option<String>, String>
where
    F: Fn(&str) -> Result<Vec<u8>, String>,
    R: Fn(&Path) -> Result<bool, String>,
{
    let app = job.home.join("Applications").join(APP);
    if !app.join(EXE).is_file() {
        return Ok(left_aside(&app).map(|old| {
            let (app, old) = (app.display(), old.display());
            format!("{app} is missing; an update cut short left the old one at {old}")
        }));
    }
    let current = version(&app)?;
    let body = (job.get)(super::LATEST)?;
    let latest: serde_json::Value =
        serde_json::from_slice(&body).map_err(|error| error.to_string())?;
    // Invariant: a night whose desktop build failed publishes without it, and yi still updates.
    let release = match super::release_asset(&latest, "yi-desktop", job.target, ".tar.gz") {
        Ok(release) => release,
        Err(why) => return Ok(Some(format!("Yi Desktop {current} left as it is: {why}"))),
    };
    if release.version == current {
        return Ok(Some(format!("Yi Desktop already {current}")));
    }
    if !job.downgrade && super::older(&release.version, &current)? {
        return Ok(Some(format!(
            "Yi Desktop already {current}, newer than the latest release {}",
            release.version
        )));
    }
    // Invariant: a bundle swapped under a live process leaves it reading files that no longer
    // match its code, the rule `just install` in `desktop/` keeps too.
    let closed = || match running(&app)? {
        true => Err(format!(
            "{} is running; quit it, then run yi update again",
            app.display()
        )),
        false => Ok(()),
    };
    closed()?;
    let archive = super::fetched(&release, job.get, job.home, job.signers)?;
    let staging = app.with_file_name(format!(".yi-desktop-new-{}", std::process::id()));
    let installed = install(&archive, &staging, &app, &release.version, closed);
    let _ = std::fs::remove_dir_all(&staging);
    installed?;
    Ok(Some(format!(
        "installed Yi Desktop {current} → {} at {}",
        release.version,
        app.display()
    )))
}

/// Invariant: `tarball::swap_in` moves the app to `Yi Desktop.old-<pid>` before the new one moves
/// in, so a kill between the two renames leaves only that.
fn left_aside(app: &Path) -> Option<std::path::PathBuf> {
    std::fs::read_dir(app.parent()?)
        .ok()?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .find(|path| {
            path.file_stem() == app.file_stem()
                && (path.extension().and_then(|end| end.to_str()))
                    .is_some_and(|end| end.starts_with("old-"))
                && path.join(EXE).is_file()
        })
}

fn install(
    archive: &[u8],
    staging: &Path,
    app: &Path,
    want: &str,
    closed: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(staging);
    tarball::untar(archive, staging).map_err(|error| format!("the release archive {error}"))?;
    let staged = staging.join(APP);
    if !staged.join(EXE).is_file() {
        return Err(format!("the release archive carries no {APP}/{EXE}"));
    }
    let said = version(&staged)?;
    if said != want {
        return Err(format!(
            "the release's {APP} is version {said}, not {want}; Yi Desktop was left as it is"
        ));
    }
    // The download takes long enough for someone to open the app.
    closed()?;
    tarball::swap_in(&staged, app)?.commit();
    Ok(())
}

/// The bundle's `CFBundleShortVersionString`, from the XML `Info.plist` package.py writes.
fn version(app: &Path) -> Result<String, String> {
    let path = app.join("Contents/Info.plist");
    let text = std::fs::read_to_string(&path).map_err(super::io(&path))?;
    text.split_once("<key>CFBundleShortVersionString</key>")
        .and_then(|(_, rest)| rest.trim_start().strip_prefix("<string>"))
        .and_then(|rest| rest.split_once("</string>"))
        .map(|(value, _)| value.trim().to_owned())
        .ok_or_else(|| format!("{} names no CFBundleShortVersionString", path.display()))
}
const RUNNING: &str = include_str!("../../../../desktop/tools/package/running.sh");

/// Whether a process command line names the executable inside `app`; raises when ps fails.
#[expect(
    clippy::disallowed_methods,
    reason = "running.sh lists this Mac's processes; install.py asks the same script"
)]
pub(super) fn running(app: &Path) -> Result<bool, String> {
    let asked = std::process::Command::new("sh")
        .args(["-c", RUNNING, "running.sh"])
        .arg(app)
        .output()
        .map_err(|error| format!("running.sh: {error}"))?;
    match asked.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!(
            "ps {}, so nothing was installed: {}",
            asked.status,
            String::from_utf8_lossy(&asked.stderr).trim()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::super::gzip_support::gzip;
    use super::super::tests::{self as yi, Signed, serving, sign, tar_entry};
    use super::*;
    use crate::plan::scratch::Scratch;

    const TARGET: &str = "aarch64-apple-darwin";

    fn plist(version: &str) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n\
             \t<key>CFBundleExecutable</key>\n\t<string>yi-desktop</string>\n\
             \t<key>CFBundleShortVersionString</key>\n\t<string>{version}</string>\n</dict>\n</plist>\n"
        )
    }

    fn installed(home: &Path, version: &str) -> Result<std::path::PathBuf, std::io::Error> {
        let app = home.join("Applications").join(APP);
        std::fs::create_dir_all(app.join("Contents/MacOS"))?;
        std::fs::write(app.join(EXE), b"old")?;
        std::fs::write(app.join("Contents/Info.plist"), plist(version))?;
        std::fs::write(app.join("Contents/stale"), b"dropped by the release")?;
        Ok(app)
    }

    fn archive(exe: &[u8], version: &str) -> Result<Vec<u8>, String> {
        let mut tar = Vec::new();
        tar_entry(&mut tar, &format!("{APP}/{EXE}"), exe)?;
        tar_entry(
            &mut tar,
            &format!("{APP}/Contents/Info.plist"),
            plist(version).as_bytes(),
        )?;
        tar.extend_from_slice(&[0; 1024]);
        Ok(gzip(&tar))
    }

    fn release(version: &str, assets: &[(&str, &str)]) -> String {
        let assets: Vec<_> = (assets.iter())
            .map(|(name, url)| serde_json::json!({"name": name, "browser_download_url": url}))
            .collect();
        serde_json::json!({"tag_name": format!("v{version}"), "assets": assets}).to_string()
    }

    fn job(
        home: &Path,
        version: &str,
        desktop: bool,
        files: &[(&str, &[u8])],
        signers: &str,
        running: &[bool],
    ) -> Result<Option<String>, String> {
        let name = format!("yi-desktop-{version}-{TARGET}.tar.gz");
        let yi = format!("yi-{version}-{TARGET}.tar.gz");
        let (digest, signature) = (format!("{name}.sha256"), format!("{name}.sig"));
        let mut assets = vec![(yi.as_str(), "yi")];
        if desktop {
            assets.extend([
                (name.as_str(), "archive"),
                (digest.as_str(), "digest"),
                (signature.as_str(), "signature"),
            ]);
        }
        let latest = release(version, &assets);
        let asked = std::cell::Cell::new(0);
        let job = Apply {
            home,
            prefix: home,
            exe: home,
            current: "unused",
            target: TARGET,
            signers,
            downgrade: false,
            get: &serving(&latest, files),
        };
        update(&job, &|_: &Path| {
            let at = asked.replace(asked.get() + 1);
            Ok(running.get(at).copied().unwrap_or_default())
        })
    }

    fn left(home: &Path) -> Result<Vec<String>, std::io::Error> {
        let mut names = std::fs::read_dir(home.join("Applications"))?
            .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
            .collect::<Result<Vec<_>, _>>()?;
        names.sort();
        Ok(names)
    }

    #[test]
    fn no_installed_app_is_left_alone_and_nothing_is_fetched()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = Scratch::new("yi-desktop-update")?;
        let home = tmp.join("home");
        std::fs::create_dir_all(home.join("Applications"))?;
        assert_eq!(job(&home, "0.2.0", true, &[], "unused\n", &[])?, None);
        assert!(left(&home)?.is_empty());
        let old = home.join("Applications/Yi Desktop.old-41");
        std::fs::rename(installed(&home, "0.1.0")?, &old)?;
        let line = job(&home, "0.2.0", true, &[], "unused\n", &[])?.ok_or("said nothing")?;
        assert!(
            line.ends_with(&format!("left the old one at {}", old.display())),
            "{line}"
        );
        Ok(())
    }

    #[test]
    fn a_signed_release_replaces_the_installed_app() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = Scratch::new("yi-desktop-update")?;
        let home = tmp.join("home");
        let app = installed(&home, "0.1.0")?;
        let packed = archive(b"new", "0.2.0")?;
        let Signed {
            digest,
            signature,
            signers,
        } = sign(&tmp, &packed)?;
        let files = [
            ("archive", &packed),
            ("digest", &digest),
            ("signature", &signature),
        ]
        .map(|(name, bytes)| (name, bytes.as_slice()));
        let opened = job(&home, "0.2.0", true, &files, &signers, &[false, true])
            .expect_err("opened during the download");
        assert!(opened.contains("is running; quit it"), "{opened}");
        assert_eq!(std::fs::read(app.join(EXE))?, b"old");
        let line = job(&home, "0.2.0", true, &files, &signers, &[])?;
        let want = format!("installed Yi Desktop 0.1.0 → 0.2.0 at {}", app.display());
        assert_eq!(line, Some(want));
        assert_eq!(std::fs::read(app.join(EXE))?, b"new");
        assert_eq!(version(&app)?, "0.2.0");
        assert!(
            !app.join("Contents/stale").exists(),
            "the whole bundle was replaced"
        );
        assert_eq!(left(&home)?, [APP], "no staging or old bundle left behind");
        let again = job(&home, "0.2.0", true, &files, &signers, &[])?;
        assert_eq!(again.as_deref(), Some("Yi Desktop already 0.2.0"));
        Ok(())
    }

    #[test]
    fn a_release_failing_any_check_leaves_the_app() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = Scratch::new("yi-desktop-update")?;
        let home = tmp.join("home");
        let app = installed(&home, "0.1.0")?;
        let (good, other) = (archive(b"new", "0.2.0")?, archive(b"new", "0.1.5")?);
        let Signed {
            digest,
            signature,
            signers,
        } = sign(&tmp, &good)?;
        let zeros = format!("{}  x\n", "0".repeat(64)).into_bytes();
        let elsewhere = tmp.join("other");
        std::fs::create_dir_all(&elsewhere)?;
        let Signed {
            digest: other_digest,
            signature: other_signature,
            signers: other_signers,
        } = sign(&elsewhere, &other)?;
        let mut bad = signature.clone();
        let mid = bad.len() / 2;
        *bad.get_mut(mid).ok_or("empty signature")? ^= 0x01;
        let cases: [([&[u8]; 3], &str, &str); 3] = [
            (
                [&good, &zeros, &signature],
                &signers,
                "the release digest does not match",
            ),
            (
                [&good, &digest, &bad],
                &signers,
                "the release signature does not verify",
            ),
            (
                [&other, &other_digest, &other_signature],
                &other_signers,
                "is version 0.1.5, not 0.2.0",
            ),
        ];
        for ([packed, sum, sig], trusted, want) in cases {
            let files = [("archive", packed), ("digest", sum), ("signature", sig)];
            let error = job(&home, "0.2.0", true, &files, trusted, &[]).expect_err(want);
            assert!(error.contains(want), "{error}");
            assert_eq!(std::fs::read(app.join(EXE))?, b"old");
            assert_eq!(version(&app)?, "0.1.0");
            assert_eq!(left(&home)?, [APP]);
        }
        Ok(())
    }

    #[test]
    fn a_running_app_or_a_release_without_it_downloads_nothing()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = Scratch::new("yi-desktop-update")?;
        let home = tmp.join("home");
        let app = installed(&home, "0.1.0")?;
        let error = job(&home, "0.2.0", true, &[], "unused\n", &[true]).expect_err("running");
        assert!(
            error.ends_with("is running; quit it, then run yi update again"),
            "{error}"
        );
        let line = job(&home, "0.2.0", false, &[], "unused\n", &[])?;
        let missing = "the release has no yi-desktop-0.2.0-aarch64-apple-darwin.tar.gz";
        assert_eq!(
            line,
            Some(format!("Yi Desktop 0.1.0 left as it is: {missing}"))
        );
        let older = job(&home, "0.0.9", true, &[], "unused\n", &[])?;
        let newer = "Yi Desktop already 0.1.0, newer than the latest release 0.0.9";
        assert_eq!(older.as_deref(), Some(newer));
        assert_eq!(std::fs::read(app.join(EXE))?, b"old");
        Ok(())
    }

    /// The whole command: a yi update that held moves the app, even when the plugin sync after it
    /// failed, and one that did not leaves the app alone.
    #[test]
    fn yi_update_moves_the_app_only_after_yi_itself() -> Result<(), Box<dyn std::error::Error>> {
        let cases: [(&[u8], i32, &str); 3] = [
            (yi::FAKE_YI, 0, "0.2.0"),
            (
                b"#!/bin/sh\n[ \"$1\" = plugin ] && exit 3\necho yi 0.2.0\n",
                1,
                "0.2.0",
            ),
            (b"#!/bin/sh\necho yi 0.1.0\n", 1, "0.1.0"),
        ];
        for (binary, code, want) in cases {
            let tmp = Scratch::new("yi-desktop-update")?;
            let (home, prefix, exe) = yi::layout(&tmp)?;
            let app = installed(&home, "0.1.0")?;
            let (mut files, mut signers) = (Vec::new(), String::new());
            for (name, packed) in [
                ("yi", yi::archive(binary, b"skill")?),
                ("yi-desktop", archive(b"new", "0.2.0")?),
            ] {
                let dir = tmp.join(name);
                std::fs::create_dir_all(&dir)?;
                let signed = sign(&dir, &packed)?;
                signers.push_str(&signed.signers);
                let name = format!("{name}-0.2.0-{TARGET}.tar.gz");
                files.push((format!("{name}.sha256"), signed.digest));
                files.push((format!("{name}.sig"), signed.signature));
                files.push((name, packed));
            }
            let files: Vec<_> = (files.iter())
                .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
                .collect();
            let assets: Vec<_> = files.iter().map(|(name, _)| (*name, *name)).collect();
            let latest = release("0.2.0", &assets);
            let job = Apply {
                home: &home,
                prefix: &prefix,
                exe: &exe,
                current: "0.1.0",
                target: TARGET,
                signers: &signers,
                downgrade: false,
                get: &serving(&latest, &files),
            };
            assert_eq!(super::super::update(&job, &|_: &Path| Ok(false)), code);
            assert_eq!(version(&app)?, want, "yi update exited {code}");
        }
        Ok(())
    }
}
