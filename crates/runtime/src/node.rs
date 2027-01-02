//! The node card and what it admits (plan sections 3.4 and 8.1): the kernels one machine
//! holds live at once, and the container a child's tool calls run in.

use std::fs::File;
use std::io::{Read, Write};
use std::num::{NonZeroU8, NonZeroUsize};
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use yi_types::config::NodeConfig;
use yi_types::node::{NodeCapacity, NodeCard};

const WORKTREE: &str = "worktree";
pub(crate) const CONTAINER: &str = "container";
pub(crate) const PROBE: Duration = Duration::from_secs(10);
const PULL: Duration = Duration::from_secs(600);
const START: Duration = Duration::from_secs(120);
const WAIT_POLL: Duration = Duration::from_millis(200);

static CONFIG: OnceLock<NodeConfig> = OnceLock::new();

/// The config's `node`, once per process before any kernel boots; unset reads the card alone.
pub fn configure(config: NodeConfig) {
    let _first_wins = CONFIG.set(config);
}

/// `node` and `hosts` of the config, once per process before any kernel boots.
pub fn configure_from(config: &yi_types::config::UserConfig) {
    configure(config.node.clone().unwrap_or_default());
    let hosts = config.hosts.iter().flatten();
    crate::place::configure_hosts(
        hosts
            .filter_map(|(name, host)| Some((name.clone(), host.ssh.clone()?)))
            .collect(),
    );
}

pub(crate) fn run(program: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    let here = std::path::PathBuf::from(".");
    let mut command = yi_tools::host_command(program, &here).map_err(|error| error.to_string())?;
    command.args(args);
    let shown = format!("{program} {}", args.join(" "));
    let capture = yi_tools::run_captured_until(command, None, None, timeout, 16_384)
        .map_err(|error| format!("`{shown}`: {error}"))?;
    match capture.exit_code {
        Some(0) => Ok(capture.stdout),
        code => Err(format!(
            "`{shown}` exited {}: {}",
            code.map_or_else(
                || "on a signal or its timeout".to_owned(),
                |c| c.to_string()
            ),
            capture.stderr.trim()
        )),
    }
}

fn memory_gb() -> u64 {
    let linux = std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| {
            let kib = text
                .lines()
                .find_map(|line| line.strip_prefix("MemTotal:"))?;
            let kib: u64 = kib.trim().trim_end_matches("kB").trim().parse().ok()?;
            Some(kib.saturating_mul(1024))
        });
    let bytes = linux.or_else(|| {
        run("sysctl", &["-n", "hw.memsize"], PROBE)
            .ok()
            .and_then(|text| text.trim().parse().ok())
    });
    bytes.unwrap_or(0) >> 30
}

/// The card a machine computes for itself: the cores less one as slots, 1 to 8.
pub fn computed(cpus: usize, mem_gb: u64, docker: bool, name: String) -> NodeCard {
    let slots = u8::try_from(cpus.saturating_sub(1).clamp(1, 8))
        .ok()
        .and_then(NonZeroU8::new)
        .unwrap_or(NonZeroU8::MIN);
    let mut isolation = vec![WORKTREE.to_owned()];
    if docker {
        isolation.push(CONTAINER.to_owned());
    }
    NodeCard {
        name,
        always_on: false,
        power: "unknown".to_owned(),
        slots,
        capacity: NodeCapacity {
            cpus: u32::try_from(cpus).unwrap_or(u32::MAX),
            mem_gb,
            extra: Default::default(),
        },
        isolation,
        price_per_hour: 0.into(),
        extra: Default::default(),
    }
}

pub fn overridden(mut card: NodeCard, config: &NodeConfig) -> NodeCard {
    if let Some(slots) = config.slots {
        card.slots = slots;
    }
    if let Some(isolation) = &config.isolation {
        card.isolation.clone_from(isolation);
    }
    card
}

/// `~/.yi/node.json` as written, computed and written on first use; a card that does not
/// parse is an error naming the file, never a silent recompute over the owner's edit.
pub fn card(home: &Path) -> Result<NodeCard, String> {
    let path = home.join(".yi/node.json");
    let card = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| format!("{}: {error}", path.display()))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let cpus = std::thread::available_parallelism().map_or(1, NonZeroUsize::get);
            let docker = run(
                "docker",
                &["version", "--format", "{{.Server.Version}}"],
                PROBE,
            );
            let name = run("hostname", &[], PROBE)
                .map_or_else(|_| "local".to_owned(), |name| name.trim().to_owned());
            let card = computed(cpus, memory_gb(), docker.is_ok(), name);
            let bytes = serde_json::to_vec_pretty(&card).map_err(|error| error.to_string())?;
            // Invariant: renamed into place, so a second process reads a whole card or none.
            std::fs::create_dir_all(home.join(".yi"))
                .and_then(|()| yi_session::replace_file(&path, &bytes))
                .map_err(|error| format!("{}: {error}", path.display()))?;
            card
        }
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    Ok(match CONFIG.get() {
        Some(config) => overridden(card, config),
        None => card,
    })
}

/// A slot held for one kernel: the flock goes with the file, so a process that dies, however
/// it dies, drops it; `None` shares a slot its family holds. `waited` is the wait's notice.
pub struct Admitted {
    pub slot: Option<File>,
    pub waited: Option<String>,
}

fn full(slots: NonZeroU8, holders: &[String]) -> String {
    format!(
        "node: {n} of {n} slots held (node.slots={n}); this kernel waits for one. Held by {}. A reaped child (rlm.delete_subagent) or an ended session frees one; a higher node.slots in config raises the bound, and removing the key lifts it.",
        holders.join("; "),
        n = slots
    )
}

pub async fn admit(
    home: &Path,
    holder: &str,
    family: Option<&Path>,
    progress: &(dyn Fn(&str) + Send + Sync),
    cancelled: &yi_tools::CancelFlag,
) -> Result<Admitted, String> {
    let cap = CONFIG.get().and_then(|config| config.slots);
    admit_under(home, cap, holder, family, progress, cancelled).await
}

/// With a `cap` every live kernel takes a free slot or waits saying who holds them, a family sharing
/// one so a parent awaiting its child cannot deadlock; without one it takes nothing and never waits.
pub async fn admit_under(
    home: &Path,
    cap: Option<NonZeroU8>,
    holder: &str,
    family: Option<&Path>,
    progress: &(dyn Fn(&str) + Send + Sync),
    cancelled: &yi_tools::CancelFlag,
) -> Result<Admitted, String> {
    let Some(cap) = cap else {
        return Ok(Admitted {
            slot: None,
            waited: None,
        });
    };
    let family = family.map(|dir| dir.to_string_lossy().into_owned());
    let dir = home.join(".yi/node/slots");
    std::fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let started = Instant::now();
    let mut told: Option<String> = None;
    loop {
        let (mut holders, mut kin) = (Vec::new(), false);
        for index in 0..cap.get() {
            let path = dir.join(format!("{index}.held"));
            let io = |error: std::io::Error| format!("{}: {error}", path.display());
            match yi_session::try_lock_file(&path).map_err(io)? {
                Ok(mut file) => {
                    let text = format!("{holder}\n{}", family.as_deref().unwrap_or_default());
                    file.set_len(0)
                        .and_then(|()| file.write_all(text.as_bytes()))
                        .map_err(io)?;
                    let waited = told.map(|notice| {
                        format!(
                            "[{notice} It waited {:.1} s and now holds slot {index}.]",
                            started.elapsed().as_secs_f64()
                        )
                    });
                    return Ok(Admitted {
                        slot: Some(file),
                        waited,
                    });
                }
                Err(mut file) => {
                    let mut text = String::new();
                    let _a_holder_mid_write_reads_blank = file.read_to_string(&mut text);
                    let mut lines = text.lines();
                    holders.push(format!(
                        "slot {index}: {}",
                        lines.next().unwrap_or_default()
                    ));
                    kin |= family.is_some() && lines.next() == family.as_deref();
                }
            }
        }
        if kin {
            return Ok(Admitted {
                slot: None,
                waited: None,
            });
        }
        let notice = full(cap, &holders);
        if cancelled() {
            return Err(format!("{notice} It stopped waiting: cancelled."));
        }
        if told.as_ref() != Some(&notice) {
            progress(&notice);
        }
        told = Some(notice);
        tokio::time::sleep(WAIT_POLL).await;
    }
}

/// The program that holds a placed lane's commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runtime {
    Docker,
    Boxlite,
}

impl Runtime {
    pub fn tag_prefix(self) -> &'static str {
        match self {
            Self::Docker => "container:",
            Self::Boxlite => "boxlite:",
        }
    }
}

/// An image its runtime takes as one argument and never as a flag: [`Image::new`] and
/// [`Image::boxlite`] build one, so no flag, journal or wall reaches the runtime unjudged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    runtime: Runtime,
    name: String,
}

/// Docker refuses a repository name past 255 characters, so a longer image is never one.
pub const IMAGE_MAX_CHARS: usize = 255;

const RECORD_BOXLITE: &str = "boxlite+";

impl Image {
    pub fn new(name: &str) -> Result<Self, String> {
        Self::checked(Runtime::Docker, name)
    }

    pub fn boxlite(name: &str) -> Result<Self, String> {
        Self::checked(Runtime::Boxlite, name)
    }

    fn checked(runtime: Runtime, name: &str) -> Result<Self, String> {
        let prefix = runtime.tag_prefix();
        let chars = name.chars().count();
        if chars > IMAGE_MAX_CHARS {
            return Err(format!(
                "isolation \"{prefix}…\" names an image of {chars} characters, past IMAGE_MAX_CHARS = {IMAGE_MAX_CHARS}"
            ));
        }
        let valid = !name.is_empty()
            && !name.starts_with('-')
            && (name.chars()).all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | ':' | '@')
            });
        match valid {
            true => Ok(Self {
                runtime,
                name: name.to_owned(),
            }),
            false => Err(format!(
                "isolation \"{prefix}{name}\" names no image: {prefix}<image> takes letters, digits and . _ - / : @, not starting with -"
            )),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.name
    }

    pub fn runtime(&self) -> Runtime {
        self.runtime
    }

    /// `container:<image>` or `boxlite:<image>`, as `--isolation` and `rlm.run` spell it.
    pub fn tag(&self) -> String {
        format!("{}{}", self.runtime.tag_prefix(), self.name)
    }

    /// The session record's spelling: a bare image is docker's, as every record before boxlite
    /// wrote it, and a boxlite image carries `boxlite+`, a prefix no image name can hold.
    pub fn record(&self) -> String {
        match self.runtime {
            Runtime::Docker => self.name.clone(),
            Runtime::Boxlite => format!("{RECORD_BOXLITE}{}", self.name),
        }
    }

    pub fn from_record(text: &str) -> Result<Self, String> {
        match text.strip_prefix(RECORD_BOXLITE) {
            Some(name) => Self::boxlite(name),
            None => Self::new(text),
        }
    }
}

impl std::fmt::Display for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

/// Where `run://<host>/<runtime>/<image>` puts a box: `local` or a name from the `hosts` config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub host: String,
    pub image: Image,
}

pub const LOCAL_HOST: &str = "local";

/// `run://<host>/<runtime>/<image>`: the host is `local` or a configured name, the runtime
/// `docker` or `boxlite`, and the image the rest of the path, which may hold `/`, `:` and `@`.
pub fn parse_address(text: &str) -> Option<Result<Address, String>> {
    let rest = text.strip_prefix("run://")?;
    let form = "run://<host>/<docker|boxlite>/<image>";
    let mut parts = rest.splitn(3, '/');
    let (host, runtime, image) = (parts.next(), parts.next(), parts.next());
    let (Some(host), Some(runtime), Some(image)) = (host, runtime, image) else {
        return Some(Err(format!("{text:?} is not {form}")));
    };
    let plain = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !plain {
        return Some(Err(format!(
            "{text:?}: the host takes letters, digits and . _ -, as in {form}"
        )));
    }
    let image = match runtime {
        "docker" => Image::new(image),
        "boxlite" => Image::boxlite(image),
        other => Err(format!(
            "{text:?}: the runtime is docker or boxlite, not {other:?}"
        )),
    };
    Some(image.map(|image| Address {
        host: host.to_owned(),
        image,
    }))
}

/// `container:<image>`, `boxlite:<image>` or a `run://local/…` address as an [`Image`]; `None`
/// for a tag that names none. An address on another host is refused: a lane lives on this machine.
pub fn image_of(tag: &str) -> Option<Result<Image, String>> {
    if let Some(address) = parse_address(tag) {
        return Some(address.and_then(|address| match address.host == LOCAL_HOST {
            true => Ok(address.image),
            false => Err(format!(
                "{tag}: a child's lane is on this machine, so it can only be placed on {LOCAL_HOST}; start a box on {} with yi.boxlite.run(on={:?})",
                address.host, address.host
            )),
        }));
    }
    match (tag.strip_prefix("container:"), tag.strip_prefix("boxlite:")) {
        (Some(name), _) => Some(Image::new(name)),
        (None, Some(name)) => Some(Image::boxlite(name)),
        (None, None) => None,
    }
}

/// One long-lived container per child over its lane, bind-mounted at the same path; removed
/// when its record drops, so a reap, a repossession and a spawn that failed after it all remove it.
#[derive(Debug)]
pub struct Container {
    name: String,
    image: Image,
    marker: Option<std::path::PathBuf>,
    boxed: Option<crate::place::LaneBox>,
    noted: Option<yi_tools::runs::Run>,
}

fn name_for(lane: &Path) -> String {
    let hash = crate::ext::content_hash(&lane.to_string_lossy());
    format!("yi-{}", hash.chars().take(12).collect::<String>())
}

/// The owner, `HOME`, folder and mounts of a container over `lane`: the lane at its own path,
/// git dirs and the lane's `.git` pointer read-only, since the host's next git runs what is there.
pub(crate) fn mount_args(lane: &Path) -> Vec<String> {
    let lane_text = lane.to_string_lossy().into_owned();
    let mut args = Vec::new();
    #[cfg(unix)]
    if let Ok(meta) = std::fs::metadata(lane) {
        use std::os::unix::fs::MetadataExt;
        args.extend([
            "--user".to_owned(),
            format!("{}:{}", meta.uid(), meta.gid()),
        ]);
    }
    args.extend(["-e", "HOME=/tmp", "-w", &lane_text].map(str::to_owned));
    let pointer = lane.join(".git");
    let mut mounts = vec![(lane.to_path_buf(), "")];
    mounts.extend(pointer.is_file().then_some((pointer, ":ro")));
    mounts.extend((yi_permission::git_dirs(lane).into_iter()).map(|dir| (dir, ":ro")));
    for (mount, mode) in mounts {
        let mount = mount.to_string_lossy();
        args.extend(["-v".to_owned(), format!("{mount}:{mount}{mode}")]);
    }
    args
}

/// Whether `container` is the one [`Container::up`] started over `dir` or a folder above it.
pub fn mounts(container: &str, dir: &Path) -> bool {
    dir.ancestors().any(|at| name_for(at) == container)
}

/// `sh -c script` in a one-shot container of `image` over `dir`, for a check in a tree no live
/// container mounts (a warm copy), what removes it if the check is killed, and if this Yi is.
pub fn run_once(
    image: &Image,
    dir: &Path,
    script: &str,
) -> (String, String, Option<yi_tools::runs::Run>) {
    if image.runtime() == Runtime::Boxlite {
        let (run, sweep) = crate::place::run_once(image, dir, script);
        return (run, sweep, None);
    }
    static CHECKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let next = CHECKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // With the time, as a dead host's row by this name may be read while a later one has its number.
    let (host, now) = (std::process::id(), yi_session::now_ms());
    let name = format!("yi-check-{host}-{now}-{next}");
    let mut args: Vec<String> = ["docker", "run", "--rm", "--name", &name]
        .map(str::to_owned)
        .to_vec();
    args.extend(mount_args(dir));
    args.extend(["--entrypoint", "sh", "--", image.as_str(), "-c", script].map(str::to_owned));
    let run: Vec<String> = args.iter().map(|arg| yi_tools::quoted(arg)).collect();
    let home = yi_tools::plugin::home();
    let noted = home.and_then(|home| yi_tools::runs::hold(&home, "check", Some(&name)));
    (run.join(" "), format!("docker rm -f {name}"), noted)
}

/// Removes the container a dead host left over `lane`, then its `marker`; a docker that does
/// not answer runs no container, so the marker goes either way.
pub fn remove_leaked(lane: &Path, marker: &Path) {
    let _none_left_is_fine = run("docker", &["rm", "-f", &name_for(lane)], PROBE);
    let _gone_already_is_fine = std::fs::remove_file(marker);
}

/// Refused before a lane is claimed: a node whose card lacks `container` places nothing.
pub fn placeable(home: &Path, image: &Image) -> Result<(), String> {
    if image.runtime() == Runtime::Boxlite {
        return yi_tools::host_command("boxlite", home).map(drop).map_err(|why| {
            format!(
                "boxlite:{image} needs the boxlite program ({why}); install it with: curl -fsSL https://sh.boxlite.ai | sh"
            )
        });
    }
    let card = card(home)?;
    if card.isolation.iter().any(|kind| kind == CONTAINER) {
        return Ok(());
    }
    Err(format!(
        "container:{image} needs docker, and this node has no container isolation (node.isolation={:?} in {}); start docker, then delete that file to recompute it or set node.isolation in config",
        card.isolation,
        home.join(".yi/node.json").display()
    ))
}

impl Container {
    pub fn up(image: &Image, lane: &Path, notice: &dyn Fn(&str)) -> Result<Self, String> {
        if image.runtime() == Runtime::Boxlite {
            let name = name_for(lane);
            let boxed = crate::place::LaneBox::up(image, lane, &name, notice)?;
            return Ok(Self {
                name,
                image: image.clone(),
                marker: None,
                boxed: Some(boxed),
                noted: None,
            });
        }
        let kept = image.clone();
        let image = image.as_str();
        let (lane_text, name) = (lane.to_string_lossy().into_owned(), name_for(lane));
        // Incident: Docker Desktop's sleeping VM answers an inspect from a cache that 404s a present
        // image, so this remove of a dead host's container runs first: the engine must answer it.
        let _none_left_is_fine = run("docker", &["rm", "-f", &name], PROBE);
        if run(
            "docker",
            &["image", "inspect", "--format", "{{.Id}}", "--", image],
            PROBE,
        )
        .is_err()
        {
            notice(&format!(
                "[node: pulling {image}: it is not on this node, and the spawn waits for the pull]"
            ));
            run("docker", &["pull", "--", image], PULL)?;
        }
        let mut args: Vec<String> = ["run", "-d", "--rm", "--name", &name, "--label"]
            .map(str::to_owned)
            .to_vec();
        args.push(format!("yi.lane={lane_text}"));
        args.extend(mount_args(lane));
        // Invariant: `--` ends docker's flags, so even an image spelled as one is never read as one.
        args.extend(["--entrypoint", "tail", "--", image, "-f", "/dev/null"].map(str::to_owned));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let id = run("docker", &args, START)?;
        let home = yi_tools::plugin::home();
        // By its id: the next host gives a container over this lane the same name.
        let id = Some(id.trim()).filter(|id| !id.is_empty()).unwrap_or(&name);
        let noted = home.and_then(|home| yi_tools::runs::hold(&home, "container", Some(id)));
        Ok(Self {
            name,
            image: kept,
            marker: None,
            boxed: None,
            noted,
        })
    }

    /// Invariant: a root's slot is reused, unlike a child's fork, so its container leaves
    /// `marker` while it lives and the next claim of the slot removes one a dead host left.
    pub fn marked(mut self, marker: std::path::PathBuf) -> Result<Self, String> {
        std::fs::write(&marker, "").map_err(|error| format!("{}: {error}", marker.display()))?;
        self.marker = Some(marker);
        Ok(self)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn image(&self) -> &Image {
        &self.image
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        if self.boxed.is_none() {
            let removed = yi_tools::runs::remove_container(&self.name);
            if let (Err(_), Some(noted)) = (removed, self.noted.take()) {
                noted.give_up();
            }
        }
        if let Some(marker) = &self.marker {
            let _swept_already_is_fine = std::fs::remove_file(marker);
        }
    }
}

#[cfg(test)]
mod image_tests {
    use super::*;

    #[test]
    fn a_tag_names_its_runtime_and_round_trips_through_its_record() -> Result<(), String> {
        let docker = image_of("container:alpine:3.20").ok_or("no docker tag")??;
        let boxed = image_of("boxlite:kalilinux/kali-rolling").ok_or("no boxlite tag")??;
        assert_eq!(
            (docker.runtime(), boxed.runtime()),
            (Runtime::Docker, Runtime::Boxlite)
        );
        assert_eq!(docker.tag(), "container:alpine:3.20");
        assert_eq!(boxed.tag(), "boxlite:kalilinux/kali-rolling");
        assert_eq!(
            docker.record(),
            "alpine:3.20",
            "a docker record stays the bare image every old record holds"
        );
        assert_eq!(Image::from_record(&docker.record())?, docker);
        assert_eq!(Image::from_record(&boxed.record())?, boxed);
        assert!(image_of("vm:alpine").is_none());
        Ok(())
    }

    #[test]
    fn an_address_names_host_runtime_and_the_whole_image_path() -> Result<(), String> {
        let found = parse_address("run://build1/boxlite/ghcr.io/o/kali:2026@sha256:ab")
            .ok_or("not an address")??;
        assert_eq!(found.host, "build1");
        assert_eq!(found.image.runtime(), Runtime::Boxlite);
        assert_eq!(found.image.as_str(), "ghcr.io/o/kali:2026@sha256:ab");
        assert!(parse_address("container:alpine").is_none());
        for bad in [
            "run://",
            "run://local",
            "run://local/boxlite",
            "run://local/boxlite/",
            "run:///boxlite/alpine",
            "run://a b/boxlite/alpine",
            "run://local/vm/alpine",
            "run://local/boxlite/--privileged",
        ] {
            assert!(
                parse_address(bad).is_some_and(|found| found.is_err()),
                "{bad}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_child_lane_takes_only_a_local_address() -> Result<(), String> {
        let here = image_of("run://local/docker/alpine:3.20").ok_or("no address")??;
        assert_eq!(here, Image::new("alpine:3.20")?);
        let refused = image_of("run://build1/boxlite/alpine").ok_or("no address")?;
        assert!(refused.is_err_and(|why| why.contains("a child's lane is on this machine")));
        Ok(())
    }

    #[test]
    fn a_record_edited_into_a_flag_is_refused_for_both_runtimes() {
        for bad in [
            "--privileged",
            "boxlite+--privileged",
            "boxlite+",
            "a b",
            "boxlite+a b",
        ] {
            assert!(Image::from_record(bad).is_err(), "{bad}");
        }
        for bad in ["boxlite:", "boxlite:-v", "boxlite:a b"] {
            assert!(image_of(bad).is_some_and(|image| image.is_err()), "{bad}");
        }
    }
}
