use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static STAGING: AtomicU64 = AtomicU64::new(0);

pub struct Pinned<'a> {
    pub label: &'a str,
    pub url: &'a str,
    pub sha256: &'a str,
    pub member: &'a str,
    pub dir: &'a Path,
    pub file: &'a str,
    /// Directories beside the member, by path under its archive root, published with it.
    pub dirs: &'a [String],
}

/// A zip published whole: `member` is the executable inside it, checked against `member_sha256`.
pub struct Unzipped<'a> {
    pub label: &'a str,
    pub url: &'a str,
    pub sha256: &'a str,
    pub member: &'a str,
    pub member_sha256: &'a str,
    pub dir: &'a Path,
}

const TREE_FILES: usize = 512;
const TREE_BYTES: usize = 4 * 1024 * 1024;

pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
    crate::tarball::download(&crate::tarball::agent().build(), url)
}

/// The digest check behind every pin: `subject` names the file or URL, `remedy` what to do
/// about a mismatch.
pub fn checked(subject: &str, bytes: &[u8], pinned_sha: &str, remedy: &str) -> Result<(), String> {
    digest_is(
        subject,
        &crate::tarball::sha256_hex(bytes),
        pinned_sha,
        remedy,
    )
}

pub fn checked_file(path: &Path, pinned_sha: &str, remedy: &str) -> Result<(), String> {
    let digest = crate::tarball::sha256_file(path).map_err(at(path))?;
    digest_is(&path.display().to_string(), &digest, pinned_sha, remedy)
}

fn digest_is(subject: &str, digest: &str, pinned_sha: &str, remedy: &str) -> Result<(), String> {
    if digest != pinned_sha {
        return Err(format!(
            "{subject} has sha256 {digest}, yi pins {pinned_sha}{remedy}"
        ));
    }
    Ok(())
}

/// Downloads through `fetch`, checks the digest before unpacking, and publishes the whole zip
/// as `dir` by one rename once its member matches `member_sha256`.
pub fn install_tree(
    pin: &Unzipped<'_>,
    fetch: impl Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<PathBuf, String> {
    let archive =
        fetch(pin.url).map_err(|error| format!("couldn't download {}: {error}", pin.label))?;
    checked(pin.url, &archive, pin.sha256, "; not installing")?;
    let adopt = || checked_file(&pin.dir.join(pin.member), pin.member_sha256, "").is_ok();
    stage(
        pin.dir,
        pin.label,
        |staging| publish_tree(staging, pin, &archive),
        adopt,
    )?;
    Ok(pin.dir.join(pin.member))
}

/// Builds `dir` in a sibling staging directory through `body`, publishes it by one rename,
/// and removes whatever staging is left; `adopt` judges a `dir` the rename lost to.
fn stage(
    dir: &Path,
    label: &str,
    body: impl FnOnce(&Path) -> Result<(), String>,
    adopt: impl Fn() -> bool,
) -> Result<(), String> {
    let parent = dir
        .parent()
        .ok_or_else(|| format!("{}: no parent to stage {label} in", dir.display()))?;
    std::fs::create_dir_all(parent).map_err(at(parent))?;
    let tick = STAGING.fetch_add(1, Ordering::Relaxed);
    let staging = parent.join(format!(".staging-{}-{tick}", std::process::id()));
    let published = body(&staging).and_then(|()| {
        // Incident: the rename can lose to a concurrent installer or find a tree a poisoned
        // cache wrote, so an existing tree is adopted only when `adopt` finds the pinned bytes.
        match std::fs::rename(&staging, dir) {
            Ok(()) => Ok(()),
            Err(_) if adopt() => Ok(()),
            Err(error) => Err(at(dir)(error)),
        }
    });
    let _ = std::fs::remove_dir_all(&staging);
    published
}

fn publish_tree(staging: &Path, pin: &Unzipped<'_>, archive: &[u8]) -> Result<(), String> {
    let unpacked = match pin.url.ends_with(".zip") {
        true => crate::tarball::unzip(archive, staging),
        false => crate::tarball::untar(archive, staging),
    };
    unpacked.map_err(|error| format!("the {} archive {error}", pin.label))?;
    let program = staging.join(pin.member);
    checked_file(&program, pin.member_sha256, "; not installing")?;
    if !crate::bootstrap::is_executable(&program) {
        return Err(format!(
            "the {} archive's {} is not executable",
            pin.label, pin.member
        ));
    }
    Ok(())
}

/// Downloads through `fetch`, checks the digest before reading a byte of the archive, and
/// publishes the member as `dir/file` by one directory rename; the archive's paths are never used.
pub fn install(
    pin: &Pinned<'_>,
    fetch: impl Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<PathBuf, String> {
    let archive =
        fetch(pin.url).map_err(|error| format!("couldn't download {}: {error}", pin.label))?;
    checked(pin.url, &archive, pin.sha256, "; not installing")?;
    // A release that publishes the program itself rather than an archive of it.
    if pin.member.is_empty() {
        return publish_pin(pin, &archive, &[]);
    }
    let tar = crate::tarball::gunzip(&archive)
        .map_err(|error| format!("the {} archive {error}", pin.label))?;
    let entries = crate::tarball::entries(&tar)
        .map_err(|error| format!("the {} archive: {error}", pin.label))?;
    let binary = (entries.iter())
        .find(|entry| entry.regular && entry.name == pin.member)
        .map(|entry| entry.bytes)
        .ok_or_else(|| format!("the {} archive carries no {}", pin.label, pin.member))?;
    let tree = tree(pin, &entries)?;
    publish_pin(pin, binary, &tree)
}

fn publish_pin(
    pin: &Pinned<'_>,
    binary: &[u8],
    tree: &[(String, &[u8])],
) -> Result<PathBuf, String> {
    let adopt = || std::fs::read(pin.dir.join(pin.file)).is_ok_and(|existing| existing == binary);
    stage(
        pin.dir,
        pin.label,
        |staging| publish(staging, pin, binary, tree),
        adopt,
    )?;
    let path = pin.dir.join(pin.file);
    crate::bootstrap::is_executable(&path)
        .then_some(path)
        .ok_or_else(|| format!("{} published but not executable", pin.label))
}

/// Each regular file under one of `pin.dirs`, by its path under the member's archive root; a
/// part that could leave the staging directory, or a tree past its caps, refuses the install.
fn tree<'t>(
    pin: &Pinned<'_>,
    entries: &[crate::tarball::Entry<'t>],
) -> Result<Vec<(String, &'t [u8])>, String> {
    let root = pin
        .member
        .rsplit_once('/')
        .map_or_else(String::new, |(base, _)| format!("{base}/"));
    let mut files = Vec::new();
    let mut bytes = 0usize;
    for dir in pin.dirs {
        let prefix = format!("{root}{dir}/");
        let before = files.len();
        for entry in entries.iter().filter(|entry| entry.regular) {
            let Some(relative) = entry.name.strip_prefix(&root) else {
                continue;
            };
            if !entry.name.starts_with(&prefix) {
                continue;
            }
            if !crate::tarball::stays_inside(relative) {
                return Err(format!(
                    "the {} archive entry {} leaves it",
                    pin.label, entry.name
                ));
            }
            bytes = bytes.saturating_add(entry.bytes.len());
            files.push((relative.to_owned(), entry.bytes));
        }
        if files.len() == before {
            return Err(format!("the {} archive carries no {prefix}", pin.label));
        }
    }
    if files.len() > TREE_FILES || bytes > TREE_BYTES {
        return Err(format!(
            "the {} archive's {} files and {bytes} bytes pass the {TREE_FILES}-file, {TREE_BYTES}-byte cap",
            pin.label,
            files.len()
        ));
    }
    Ok(files)
}

fn publish(
    staging: &Path,
    pin: &Pinned<'_>,
    binary: &[u8],
    tree: &[(String, &[u8])],
) -> Result<(), String> {
    std::fs::create_dir_all(staging).map_err(at(staging))?;
    for (relative, bytes) in tree {
        let path = staging.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(at(parent))?;
        }
        std::fs::write(&path, bytes).map_err(at(&path))?;
    }
    let file = staging.join(pin.file);
    std::fs::write(&file, binary).map_err(at(&file))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))
            .map_err(at(&file))?;
    }
    Ok(())
}

fn at(path: &Path) -> impl Fn(std::io::Error) -> String + '_ {
    move |error| format!("{}: {error}", path.display())
}

#[cfg(test)]
#[cfg(unix)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn tar_entry(out: &mut Vec<u8>, name: &str, typeflag: u8, data: &[u8]) {
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        header[124..136].copy_from_slice(format!("{:011o}\0", data.len()).as_bytes());
        header[156] = typeflag;
        header[257..262].copy_from_slice(b"ustar");
        out.extend_from_slice(&header);
        out.extend_from_slice(data);
        out.resize(out.len().div_ceil(512) * 512, 0);
    }

    pub(crate) fn gzip(tar: &[u8]) -> Vec<u8> {
        let mut out = vec![0x1f, 0x8b, 8, 0x08, 0, 0, 0, 0, 0, 3];
        out.extend_from_slice(b"uv.tar\0");
        out.extend(miniz_oxide::deflate::compress_to_vec(tar, 6));
        out.extend_from_slice(&yi_types::compress::crc32(tar.iter().copied()).to_le_bytes());
        out.extend_from_slice(&u32::try_from(tar.len()).unwrap_or(0).to_le_bytes());
        out
    }

    #[test]
    fn sixteen_threads_installing_one_pin_publish_it_once_and_leave_no_staging()
    -> Result<(), Box<dyn std::error::Error>> {
        let scratch = crate::scratch::Scratch::new("pinned-race")?;
        let home = scratch.home()?;
        let mut tar = Vec::new();
        tar_entry(&mut tar, "tool-1.0/tool", b'0', b"#!/bin/sh\necho tool\n");
        tar.extend_from_slice(&[0; 1024]);
        let bytes = gzip(&tar);
        let sha256 = crate::tarball::sha256_hex(&bytes);
        let dir = home.join("plugins/tool/1.0");
        let pin = Pinned {
            label: "tool 1.0",
            url: "https://example.invalid/tool.tar.gz",
            sha256: &sha256,
            member: "tool-1.0/tool",
            dir: &dir,
            file: "tool",
            dirs: &[],
        };
        let results: Vec<Result<PathBuf, String>> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..16)
                .map(|_| scope.spawn(|| install(&pin, |_| Ok(bytes.clone()))))
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap_or_else(|_| Err("panicked".to_owned())))
                .collect()
        });
        for result in results {
            assert_eq!(result?, dir.join("tool"));
        }
        assert_eq!(std::fs::read(dir.join("tool"))?, b"#!/bin/sh\necho tool\n");
        let left: Vec<_> = std::fs::read_dir(home.join("plugins/tool"))?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<Result<_, _>>()?;
        assert_eq!(left, ["1.0"], "no staging left behind");
        Ok(())
    }
}
