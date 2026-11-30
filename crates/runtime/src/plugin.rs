use std::path::{Path, PathBuf};

pub use yi_tools::plugin::{ENGINE, PLUGINS, Plugin, Shape};

pub use yi_kernel::pinned::fetch;

pub enum State {
    Installed(PathBuf),
    /// Versions on disk, none of them the one this yi pins.
    Stale(Vec<String>),
    OnPath(PathBuf),
    Missing,
    Unsupported,
}

pub fn state(plugin: &Plugin, home: &Path) -> State {
    if let Some(path) = plugin.installed(home) {
        return State::Installed(path);
    }
    let stale = versions(plugin, home);
    if !stale.is_empty() {
        return State::Stale(stale);
    }
    match plugin.found(home) {
        Some(path) => State::OnPath(path),
        None if plugin.asset().is_none() => State::Unsupported,
        None => State::Missing,
    }
}

/// Installs the pinned version, then deletes the older ones; a newer one belongs to a newer yi
/// sharing this home, which would lose its plugin mid-session if this deleted it.
pub fn add(
    plugin: &Plugin,
    home: &Path,
    fetch: impl Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<PathBuf, String> {
    if plugin.name != yi_tools::plugin::BROWSER {
        return add_pin(plugin, home, &fetch);
    }
    plugin.asset().ok_or_else(|| unsupported(plugin))?;
    // Invariant: its daemon runs only the pinned Chrome in a box, so Chrome comes first and a failed
    // download leaves no browser to judge.
    let chrome = Plugin::named("chrome").ok_or("no chrome row")?;
    let chrome = add_pin(chrome, home, &fetch)?;
    let path = add_pin(plugin, home, &fetch)?;
    yi_tools::plugin::write_browser_box(home, &chrome)?;
    Ok(path)
}

fn add_pin(
    plugin: &Plugin,
    home: &Path,
    fetch: impl Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<PathBuf, String> {
    let whole = plugin.skills.is_empty() || plugin.skill_root(home).is_some();
    let aside = match !whole && plugin.installed(home).is_some() {
        // Incident: a program-only install from before the row named skills blocks the publish
        // rename; deleting it first lost a working install to a refused download.
        true => Some(yi_kernel::tarball::set_aside(&plugin.dir(home))?),
        false => None,
    };
    let installed = install_pin(plugin, home, fetch);
    match (aside, &installed) {
        (Some(aside), Ok(_)) => aside.commit(),
        (Some(aside), Err(why)) => aside.restore().map_err(|error| format!("{why}; {error}"))?,
        (None, _) => {}
    }
    let path = installed?;
    for version in versions(plugin, home) {
        if older(&version, plugin.version) {
            let old = plugin.root(home).join(&version);
            match std::fs::remove_dir_all(&old) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("{}: {error}", old.display()));
                }
                _ => {}
            }
        }
    }
    Ok(path)
}

fn install_pin(
    plugin: &Plugin,
    home: &Path,
    fetch: impl Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<PathBuf, String> {
    if let Some(path) = plugin.installed(home) {
        return verified(plugin, &path);
    }
    let asset = plugin.asset().ok_or_else(|| unsupported(plugin))?;
    let label = format!("{} {}", plugin.name, plugin.version);
    if plugin.shape == Shape::Tree {
        let tree = yi_kernel::pinned::Unzipped {
            label: &label,
            url: asset.url,
            sha256: asset.sha256,
            member: asset.member,
            member_sha256: asset.member_sha256,
            dir: &plugin.dir(home),
        };
        return yi_kernel::pinned::install_tree(&tree, fetch);
    }
    let pin = yi_kernel::pinned::Pinned {
        label: &label,
        url: asset.url,
        sha256: asset.sha256,
        member: asset.member,
        dir: &plugin.dir(home),
        file: plugin.name,
        dirs: &(plugin.skills.iter())
            .map(|skill| format!("skills/{skill}"))
            .collect::<Vec<_>>(),
    };
    yi_kernel::pinned::install(&pin, fetch)
}

pub fn remove(plugin: &Plugin, home: &Path) -> Result<bool, String> {
    let root = plugin.root(home);
    match std::fs::remove_dir_all(&root) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("{}: {error}", root.display())),
    }
}

/// The plugins the user installed at some version, which `yi plugin sync` brings to the pin.
pub fn chosen(plugin: &Plugin, home: &Path) -> bool {
    plugin.installed(home).is_some() || !versions(plugin, home).is_empty()
}

pub fn unsupported(plugin: &Plugin) -> String {
    if plugin.name == yi_tools::plugin::BROWSER {
        return format!(
            "yi pins no {} build for {}/{}, and a copy on PATH is refused: its Chrome would have no sandbox",
            plugin.name,
            std::env::consts::OS,
            std::env::consts::ARCH
        );
    }
    format!(
        "yi pins no {} build for {}/{}; build it from source and put it on PATH",
        plugin.name,
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

/// Incident: a file already at the pinned path can come from a restored CI cache or any process
/// with the user's authority, so its digest is re-checked before yi adopts it as the pin.
fn verified(plugin: &Plugin, path: &Path) -> Result<PathBuf, String> {
    let Some(asset) = plugin.asset() else {
        return Ok(path.to_path_buf());
    };
    let remedy = match plugin.name == ENGINE.name {
        true => format!(
            ": delete {} then `yi browser install`",
            path.parent().unwrap_or(path).display()
        ),
        false => format!(
            ": `yi plugin remove {}` then `yi plugin add {}`",
            plugin.name, plugin.name
        ),
    };
    yi_kernel::pinned::checked_file(path, asset.member_sha256, &remedy)?;
    Ok(path.to_path_buf())
}

/// The one sentence naming a stale install and its remedy, wherever a user reads it.
pub fn stale_line(plugin: &Plugin, versions: &[String]) -> String {
    format!(
        "{} installed, this yi pins {}: yi plugin sync",
        versions.join(", "),
        plugin.version
    )
}

/// Dotted numeric versions compared part by part; anything else is never called older.
fn older(version: &str, than: &str) -> bool {
    let parts =
        |text: &str| -> Option<Vec<u64>> { text.split('.').map(|p| p.parse().ok()).collect() };
    matches!((parts(version), parts(than)), (Some(a), Some(b)) if a < b)
}

/// Published versions other than the pinned one; a staging directory starts with a dot.
fn versions(plugin: &Plugin, home: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(plugin.root(home)) else {
        return Vec::new();
    };
    let mut found: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.') && name != plugin.version)
        .collect();
    found.sort();
    found
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;
    use yi_tools::plugin::Asset;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Ustar members in a gzip of stored deflate blocks, which is what a release tarball is to
    /// the unpacker; the digest, not the CRC, is what yi checks.
    fn archive(members: &[(&str, &[u8])]) -> Result<Vec<u8>, std::num::TryFromIntError> {
        let mut tar = Vec::new();
        for (member, body) in members {
            let mut header = vec![0u8; 512];
            header[..member.len()].copy_from_slice(member.as_bytes());
            header[124..136].copy_from_slice(format!("{:011o}\0", body.len()).as_bytes());
            header[156] = b'0';
            header[257..262].copy_from_slice(b"ustar");
            tar.extend(header);
            tar.extend_from_slice(body);
            tar.resize(tar.len().div_ceil(512) * 512, 0);
        }
        tar.extend([0; 1024]);
        let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3, 1];
        let len = u16::try_from(tar.len())?;
        out.extend(len.to_le_bytes());
        out.extend((!len).to_le_bytes());
        out.extend(&tar);
        out.extend([0; 8]);
        Ok(out)
    }

    const BINARY: (&str, &[u8]) = ("tool-2.0/tool", b"#!/bin/sh\necho tool\n");
    const SKILL: (&str, &[u8]) = (
        "tool-2.0/skills/tool-map/SKILL.md",
        b"---\nname: tool-map\n---\n",
    );

    fn plugin(bytes: &[u8], member: &[u8], here: bool) -> Plugin {
        let sha256 = Box::leak(yi_kernel::tarball::sha256_hex(bytes).into_boxed_str());
        let member_sha256 = Box::leak(yi_kernel::tarball::sha256_hex(member).into_boxed_str());
        let assets: &'static [Asset] = Box::leak(Box::new([Asset {
            os: if here { std::env::consts::OS } else { "plan9" },
            arch: std::env::consts::ARCH,
            url: "https://example.invalid/tool-2.0.tar.gz",
            sha256,
            member_sha256,
            member: "tool-2.0/tool",
        }]));
        Plugin {
            name: "tool",
            version: "2.0",
            summary: "a test tool",
            shape: Shape::Program,
            card: "tool card",
            skills: &["tool-map"],
            assets,
        }
    }

    #[test]
    fn add_publishes_the_pin_and_deletes_the_older_version_it_replaces() -> TestResult {
        let scratch = crate::scratch::Scratch::new("plugin-add")?;
        let home = scratch.home()?;
        let notes = ("tool-2.0/skills/tool-map/notes.md", &b"notes"[..]);
        let other = ("tool-2.0/skills/tool-mcp/SKILL.md", &b"unlisted"[..]);
        let bytes = archive(&[BINARY, SKILL, notes, other])?;
        let tool = plugin(&bytes, BINARY.1, true);
        assert!(matches!(state(&tool, &home), State::Missing));
        let old = tool.root(&home).join("1.0");
        std::fs::create_dir_all(&old)?;
        std::fs::write(old.join("tool"), "old")?;
        assert!(matches!(state(&tool, &home), State::Stale(v) if v == ["1.0"]));
        assert!(
            chosen(&tool, &home),
            "a stale install is one sync brings forward"
        );
        let newer = tool.root(&home).join("10.0");
        std::fs::create_dir_all(&newer)?;
        let path = add(&tool, &home, |_| Ok(bytes.clone()))?;
        assert!(
            newer.exists(),
            "a newer yi's version is not this yi's to delete"
        );
        assert_eq!(path, tool.dir(&home).join("tool"));
        assert_eq!(std::fs::read(&path)?, b"#!/bin/sh\necho tool\n");
        let skills = tool.skill_root(&home).ok_or("no skill root")?;
        assert_eq!(std::fs::read(skills.join("tool-map/notes.md"))?, b"notes");
        assert!(
            !skills.join("tool-mcp").exists(),
            "only the listed skills are published"
        );
        assert!(!old.exists(), "the replaced version is deleted");
        assert!(matches!(state(&tool, &home), State::Installed(_)));
        assert!(remove(&tool, &home)?);
        assert!(
            !remove(&tool, &home)?,
            "a second remove has nothing to remove"
        );
        assert!(matches!(state(&tool, &home), State::Missing));
        assert!(!chosen(&tool, &home));
        Ok(())
    }

    #[test]
    fn a_tampered_download_or_a_target_with_no_build_installs_nothing() -> TestResult {
        let scratch = crate::scratch::Scratch::new("plugin-refused")?;
        let home = scratch.home()?;
        let tool = plugin(
            &archive(&[("tool-2.0/tool", b"genuine"), SKILL])?,
            b"genuine",
            true,
        );
        let tampered = archive(&[("tool-2.0/tool", b"tampered"), SKILL])?;
        let error = add(&tool, &home, |_| Ok(tampered.clone()))
            .err()
            .ok_or("installed")?;
        assert!(error.contains("not installing"), "{error}");
        let elsewhere = plugin(&tampered, b"tampered", false);
        let error = add(&elsewhere, &home, |_| Err("never asked".to_owned()))
            .err()
            .ok_or("installed")?;
        assert!(
            error.contains("build it from source and put it on PATH"),
            "{error}"
        );
        assert!(matches!(state(&elsewhere, &home), State::Unsupported));
        assert!(!tool.root(&home).join("2.0").exists());
        Ok(())
    }

    #[test]
    fn a_tampered_file_at_the_pinned_path_is_not_adopted() -> TestResult {
        let scratch = crate::scratch::Scratch::new("plugin-poisoned")?;
        let home = scratch.home()?;
        let bytes = archive(&[BINARY, SKILL])?;
        let tool = plugin(&bytes, BINARY.1, true);
        let pinned = tool.dir(&home);
        std::fs::create_dir_all(pinned.join("skills/tool-map"))?;
        std::fs::write(pinned.join("skills/tool-map/SKILL.md"), SKILL.1)?;
        std::fs::write(pinned.join("tool"), "poisoned")?;
        let error = add(&tool, &home, |_| {
            Err("a download must not be needed".to_owned())
        })
        .err()
        .ok_or("the tampered file was adopted")?;
        assert!(error.contains("yi pins"), "{error}");
        Ok(())
    }

    #[test]
    fn a_skill_path_leaving_the_archive_or_a_missing_skill_installs_nothing() -> TestResult {
        let scratch = crate::scratch::Scratch::new("plugin-skill-refused")?;
        let home = scratch.home()?;
        let escape = ("tool-2.0/skills/tool-map/../../../escape", &b"out"[..]);
        for (members, why) in [
            (vec![BINARY, SKILL, escape], "leaves it"),
            (vec![BINARY], "carries no tool-2.0/skills/tool-map/"),
        ] {
            let bytes = archive(&members)?;
            let error = add(
                &plugin(&bytes, BINARY.1, true),
                &home,
                |_| Ok(bytes.clone()),
            )
            .err()
            .ok_or("installed")?;
            assert!(error.contains(why), "{error}");
            assert!(!home.join(".yi/plugins/tool/2.0").exists(), "{why}");
        }
        assert!(!home.join(".yi/escape").exists() && !home.join("escape").exists());
        Ok(())
    }

    #[test]
    fn an_install_without_its_skills_keeps_it_through_a_refused_download_then_gains_them()
    -> TestResult {
        let scratch = crate::scratch::Scratch::new("plugin-skills-later")?;
        let home = scratch.home()?;
        let bytes = archive(&[BINARY, SKILL])?;
        let tool = plugin(&bytes, BINARY.1, true);
        std::fs::create_dir_all(tool.dir(&home))?;
        std::fs::write(tool.dir(&home).join("tool"), BINARY.1)?;
        assert!(tool.skill_root(&home).is_none());
        let tampered = archive(&[("tool-2.0/tool", b"tampered"), SKILL])?;
        let outcome = add(&tool, &home, |_| Ok(tampered.clone()));
        let error = outcome.err().ok_or("installed")?;
        assert!(error.contains("not installing"), "{error}");
        assert_eq!(
            std::fs::read(tool.dir(&home).join("tool"))?,
            BINARY.1,
            "a refused download keeps the working install"
        );
        add(&tool, &home, |_| Ok(bytes.clone()))?;
        let skills = tool
            .skill_root(&home)
            .ok_or("the skills were not published")?;
        assert!(skills.join("tool-map/SKILL.md").is_file());
        Ok(())
    }

    #[test]
    fn a_concurrent_publish_survives_this_session_s_failed_restore() -> TestResult {
        let scratch = crate::scratch::Scratch::new("plugin-concurrent")?;
        let home = scratch.home()?;
        let tampered = archive(&[("tool-2.0/tool", b"tampered"), SKILL])?;
        let tool = plugin(&archive(&[BINARY, SKILL])?, BINARY.1, true);
        let dir = tool.dir(&home);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("tool"), b"previous")?;
        let outcome = add(&tool, &home, |_| {
            std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
            std::fs::write(dir.join("tool"), BINARY.1).map_err(|error| error.to_string())?;
            Ok(tampered.clone())
        });
        let error = outcome.err().ok_or("installed")?;
        assert!(error.contains("not installing"), "{error}");
        assert_eq!(
            std::fs::read(dir.join("tool"))?,
            BINARY.1,
            "a failed restore must not delete the concurrent publish"
        );
        Ok(())
    }

    #[test]
    fn an_aside_left_behind_by_a_dead_process_is_not_a_published_version() -> TestResult {
        let scratch = crate::scratch::Scratch::new("plugin-aside-visible")?;
        let home = scratch.home()?;
        let bytes = archive(&[BINARY, SKILL])?;
        let tool = plugin(&bytes, BINARY.1, true);
        let dir = tool.dir(&home);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("tool"), b"previous")?;
        let aside = yi_kernel::tarball::set_aside(&dir)?;
        assert!(
            matches!(state(&tool, &home), State::Missing),
            "a dead process's aside must not read as a published version"
        );
        assert!(!chosen(&tool, &home));
        let held = aside.held().ok_or("nothing was set aside")?;
        assert!(
            held.join("tool").is_file(),
            "the aside kept the working install"
        );
        Ok(())
    }
}
