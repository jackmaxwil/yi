//! Adaptive admission: a new child or lane is admitted while the host has room, never against a fixed count.

use std::fmt;
use std::num::NonZeroUsize;
use std::path::Path;
use std::time::Duration;
const LOAD_PER_CPU_MILLI: u64 = 4_000;
const MEM_FLOOR_KIB: u64 = 512 * 1024;
const MEM_PER_LIVE_KIB: u64 = 64 * 1024;
const DISK_FLOOR_KIB: u64 = 2 * 1024 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostSample {
    pub cpus: NonZeroUsize,
    pub load1_milli: Option<u64>,
    pub mem_free_kib: Option<u64>,
    pub disk_free_kib: Option<u64>,
    pub disk_size_kib: Option<u64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resource {
    Memory,
    Disk,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refusal {
    pub resource: Resource,
    pub have: u64,
    pub need: u64,
    pub live: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    Admit,
    Refuse(Refusal),
}

/// A reading of the machine's own load, reported to a spawner and never refused on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Load {
    pub milli: u64,
    pub cpus: NonZeroUsize,
}

impl Load {
    pub fn cap_milli(&self) -> u64 {
        u64::try_from(self.cpus.get())
            .unwrap_or(u64::MAX)
            .saturating_mul(LOAD_PER_CPU_MILLI)
    }

    fn heavy(&self) -> bool {
        self.milli > self.cap_milli()
    }
}

impl fmt::Display for Load {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let cores = match self.cpus.get() {
            1 => "1 processor".to_owned(),
            many => format!("{many} processors"),
        };
        write!(
            f,
            "load average x1000 (1 minute) is {} on {cores}, over the {} the host is sized for",
            self.milli,
            self.cap_milli()
        )
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (what, have, need) = match self.resource {
            Resource::Memory => (
                "free memory KiB",
                self.have.to_string(),
                format!("at least {}", self.need),
            ),
            Resource::Disk => (
                "free disk KiB on the lanes volume",
                self.have.to_string(),
                format!("at least {}", self.need),
            ),
        };
        write!(
            f,
            "the host has no room for another session: {what} is {have}, needs {need} with {} live. [admitted over refused by host load, memory and disk, no fixed count] wait for a child to finish or reap one with rlm.delete_subagent, then retry",
            self.live
        )
    }
}

pub fn admit(sample: &HostSample, live: usize) -> Admission {
    let mem_need = MEM_FLOOR_KIB.saturating_add(
        u64::try_from(live)
            .unwrap_or(u64::MAX)
            .saturating_mul(MEM_PER_LIVE_KIB),
    );
    if let Some(free) = sample.mem_free_kib
        && free < mem_need
    {
        return refuse(Resource::Memory, free, mem_need, live);
    }
    // Incident: a CI job's 2 GiB scratch volume never has 2 GiB free, so every lane and second child on it was refused.
    let disk_floor = DISK_FLOOR_KIB.min(sample.disk_size_kib.map_or(u64::MAX, |size| size / 10));
    if let Some(free) = sample.disk_free_kib
        && free < disk_floor
    {
        return refuse(Resource::Disk, free, disk_floor, live);
    }
    Admission::Admit
}

fn refuse(resource: Resource, have: u64, need: u64, live: usize) -> Admission {
    Admission::Refuse(Refusal {
        resource,
        have,
        need,
        live,
    })
}

pub fn sample(lanes_volume: &Path) -> HostSample {
    let df = lanes_volume
        .to_str()
        .and_then(|path| run("df", &["-Pk", path]));
    sample_from(
        std::thread::available_parallelism().unwrap_or(NonZeroUsize::MIN),
        std::fs::read_to_string("/proc/cpuinfo").ok().as_deref(),
        df.as_deref(),
    )
}

pub(crate) fn sample_from(
    share: NonZeroUsize,
    cpuinfo: Option<&str>,
    df: Option<&str>,
) -> HostSample {
    let disk = |column| df.and_then(|text| parse_df_kib(text, column));
    HostSample {
        cpus: load_cpus(share, cpuinfo),
        load1_milli: load1_milli(),
        mem_free_kib: mem_free_kib(),
        disk_free_kib: disk(3),
        disk_size_kib: disk(1),
    }
}

static FIXED: std::sync::OnceLock<HostSample> = std::sync::OnceLock::new();

const ROOMY: HostSample = HostSample {
    cpus: NonZeroUsize::MIN.saturating_add(7),
    load1_milli: Some(1_000),
    mem_free_kib: Some(16 * 1024 * 1024),
    disk_free_kib: Some(100 * 1024 * 1024),
    disk_size_kib: Some(500 * 1024 * 1024),
};

/// Incident: 68 tests failed on a loaded Mac and one forge run in eight on its shared VM, each
/// refused by the live load; a test fixes its process to a roomy host, which no binary path does.
#[doc(hidden)]
pub fn fix_roomy_sample() {
    let _first_wins = FIXED.set(ROOMY);
}

/// The reading [`yi_types::HOST_SAMPLE_VAR`] pins, a part it leaves out unread; `None` when the
/// text names an unknown part or a number that does not parse, so a typo reads the live host.
pub fn pinned(text: &str) -> Option<HostSample> {
    let mut host = HostSample {
        cpus: NonZeroUsize::MIN,
        load1_milli: None,
        mem_free_kib: None,
        disk_free_kib: None,
        disk_size_kib: None,
    };
    for part in text.split_whitespace() {
        let (name, value) = part.split_once('=')?;
        let value: u64 = value.parse().ok()?;
        match name {
            "cpus" => host.cpus = NonZeroUsize::new(usize::try_from(value).ok()?)?,
            "load" => host.load1_milli = Some(value),
            "mem" => host.mem_free_kib = Some(value),
            "disk" => host.disk_free_kib = Some(value),
            "disk_size" => host.disk_size_kib = Some(value),
            _ => return None,
        }
    }
    Some(host)
}

pub fn check(lanes_volume: &Path, live: usize) -> Result<Option<Load>, Refusal> {
    let host = host(lanes_volume);
    match admit(&host, live) {
        Admission::Refuse(refusal) => Err(refusal),
        Admission::Admit => Ok(load_of(&host)),
    }
}

/// Incident: a loaded Mac refused children on a box with capacity, and the load average counts
/// every job on the machine, so a high reading rides the spawn's reply while memory and disk refuse.
fn host(lanes_volume: &Path) -> HostSample {
    let set = || std::env::var(yi_types::HOST_SAMPLE_VAR).ok();
    (FIXED.get().copied())
        .or_else(|| set().as_deref().and_then(pinned))
        .unwrap_or_else(|| sample(lanes_volume))
}

fn load_of(host: &HostSample) -> Option<Load> {
    let load = Load {
        milli: host.load1_milli?,
        cpus: host.cpus,
    };
    load.heavy().then_some(load)
}

/// Incident: a CI job held to 3 of its machine's 12 processors weighed the whole machine's load of 18
/// against its own share, and refused every second child. The load average counts every processor.
pub(crate) fn load_cpus(share: NonZeroUsize, cpuinfo: Option<&str>) -> NonZeroUsize {
    let listed = |text: &str| {
        text.lines()
            .filter(|line| line.starts_with("processor"))
            .count()
    };
    NonZeroUsize::new(cpuinfo.map_or(0, listed)).map_or(share, |machine| machine.max(share))
}

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

fn run(program: &str, args: &[&str]) -> Option<String> {
    crate::node::run(program, args, PROBE_TIMEOUT).ok()
}

fn load1_milli() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/loadavg")
        .ok()
        .or_else(|| run("sysctl", &["-n", "vm.loadavg"]))?;
    parse_load1_milli(&text)
}

pub(crate) fn parse_load1_milli(text: &str) -> Option<u64> {
    let first = text
        .split(|c: char| c.is_whitespace() || c == '{' || c == '}')
        .find(|token| !token.is_empty())?;
    let load: f64 = first.parse().ok()?;
    (load.is_finite() && load >= 0.0).then(|| (load * 1000.0).round() as u64)
}

fn mem_free_kib() -> Option<u64> {
    if let Ok(text) = std::fs::read_to_string("/proc/meminfo") {
        return parse_meminfo_available_kib(&text);
    }
    parse_vm_stat_free_kib(&run("vm_stat", &[])?)
}

pub(crate) fn parse_meminfo_available_kib(text: &str) -> Option<u64> {
    let line = text
        .lines()
        .find(|line| line.starts_with("MemAvailable:"))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

pub(crate) fn parse_vm_stat_free_kib(text: &str) -> Option<u64> {
    let header = text.lines().next()?;
    let page_bytes: u64 = header
        .split("page size of ")
        .nth(1)?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    let pages = |name: &str| -> u64 {
        text.lines()
            .find_map(|line| line.strip_prefix(name))
            .and_then(|rest| rest.trim().trim_end_matches('.').parse().ok())
            .unwrap_or(0)
    };
    let total = pages("Pages free:")
        .saturating_add(pages("Pages inactive:"))
        .saturating_add(pages("Pages speculative:"));
    Some(total.saturating_mul(page_bytes) / 1024)
}

pub(crate) fn parse_df_kib(text: &str, column: usize) -> Option<u64> {
    let row = text.lines().nth(1)?;
    row.split_whitespace().nth(column)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roomy() -> HostSample {
        ROOMY
    }

    #[test]
    fn adaptive_admits_far_past_eight_while_the_host_has_room() {
        assert_eq!(admit(&roomy(), 200), Admission::Admit);
    }

    #[test]
    fn a_loaded_host_is_reported_to_the_spawner_and_still_admitted()
    -> Result<(), Box<dyn std::error::Error>> {
        let sample = HostSample {
            load1_milli: Some(40_000),
            ..roomy()
        };
        assert_eq!(admit(&sample, 3), Admission::Admit);
        let Some(load) = load_of(&sample) else {
            return Err("expected a load report".into());
        };
        assert_eq!((load.milli, load.cap_milli()), (40_000, 32_000));
        let text = load.to_string();
        assert!(text.contains("40000") && text.contains("32000"), "{text}");
        let calm = HostSample {
            load1_milli: Some(1_000),
            ..roomy()
        };
        assert_eq!(load_of(&calm), None, "a calm host says nothing");
        Ok(())
    }

    #[test]
    fn adaptive_load_is_weighed_against_the_whole_machine_not_a_capped_share() {
        let cpus = |n: usize| NonZeroUsize::new(n).unwrap_or(NonZeroUsize::MIN);
        let stanza = |n: usize| {
            format!(
                "processor\t: {n}\nvendor_id\t: GenuineIntel\nmodel name\t: 13th Gen Intel(R) Core(TM) i9-13900HK\n\n"
            )
        };
        let machine: String = (0..12).map(stanza).collect();
        let job = HostSample {
            cpus: load_cpus(cpus(3), Some(&machine)),
            load1_milli: Some(18_460),
            ..roomy()
        };
        assert_eq!(admit(&job, 1), Admission::Admit);
        assert_eq!(load_cpus(cpus(8), Some(&stanza(0))), cpus(8));
        assert_eq!(load_cpus(cpus(3), Some("hw.ncpu: 16\n")), cpus(3));
        assert_eq!(load_cpus(cpus(3), None), cpus(3));
    }

    #[test]
    fn a_loaded_host_never_keeps_work_from_starting() {
        let sample = HostSample {
            load1_milli: Some(900_000),
            ..roomy()
        };
        for live in [0, 1, 9] {
            assert_eq!(admit(&sample, live), Admission::Admit, "live {live}");
        }
    }

    #[test]
    fn adaptive_memory_headroom_grows_with_live_children() -> Result<(), Box<dyn std::error::Error>>
    {
        let sample = HostSample {
            mem_free_kib: Some(MEM_FLOOR_KIB + 5 * MEM_PER_LIVE_KIB),
            ..roomy()
        };
        assert_eq!(admit(&sample, 5), Admission::Admit);
        let Admission::Refuse(refusal) = admit(&sample, 6) else {
            return Err("expected a refusal".into());
        };
        assert_eq!(refusal.resource, Resource::Memory);
        assert_eq!(refusal.need, MEM_FLOOR_KIB + 6 * MEM_PER_LIVE_KIB);
        Ok(())
    }

    #[test]
    fn adaptive_refuses_on_low_disk() -> Result<(), Box<dyn std::error::Error>> {
        let sample = HostSample {
            disk_free_kib: Some(DISK_FLOOR_KIB - 1),
            ..roomy()
        };
        let Admission::Refuse(refusal) = admit(&sample, 1) else {
            return Err("expected a refusal".into());
        };
        assert_eq!(refusal.resource, Resource::Disk);
        Ok(())
    }

    #[test]
    fn adaptive_disk_floor_is_a_tenth_of_a_volume_smaller_than_twenty_gib()
    -> Result<(), Box<dyn std::error::Error>> {
        let scratch = |free: u64| HostSample {
            disk_free_kib: Some(free),
            disk_size_kib: Some(DISK_FLOOR_KIB),
            ..roomy()
        };
        assert_eq!(admit(&scratch(2_096_564), 0), Admission::Admit);
        assert_eq!(admit(&scratch(DISK_FLOOR_KIB / 10), 1), Admission::Admit);
        let Admission::Refuse(refusal) = admit(&scratch(DISK_FLOOR_KIB / 10 - 1), 1) else {
            return Err("expected a refusal".into());
        };
        assert_eq!(
            (refusal.resource, refusal.need),
            (Resource::Disk, DISK_FLOOR_KIB / 10)
        );
        Ok(())
    }

    /// Dies with a misspelt pin read as a roomy host: a typo must leave the live reading in force.
    #[test]
    fn a_pinned_reading_names_known_parts_or_pins_nothing() {
        let pinned = super::pinned("cpus=1 load=4001");
        assert_eq!(pinned.map(|host| host.load1_milli), Some(Some(4001)));
        for typo in ["cpus=1 loads=1", "cpus=0", "load=high", "cpus"] {
            assert_eq!(super::pinned(typo), None, "{typo}");
        }
    }

    #[test]
    fn adaptive_unreadable_resources_do_not_block_admission() {
        let sample = HostSample {
            load1_milli: None,
            mem_free_kib: None,
            disk_free_kib: None,
            ..roomy()
        };
        assert_eq!(admit(&sample, 50), Admission::Admit);
    }

    #[test]
    fn adaptive_parsers_read_real_producer_output() {
        assert_eq!(parse_load1_milli("{ 2.34 1.80 1.51 }\n"), Some(2_340));
        assert_eq!(parse_load1_milli("0.05 0.10 0.20 1/300 999\n"), Some(50));
        assert_eq!(parse_load1_milli(""), None);
        assert_eq!(
            parse_meminfo_available_kib("MemTotal: 1 kB\nMemAvailable:   4096 kB\n"),
            Some(4096)
        );
        let vm_stat = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free:                               100.\nPages active:                             999.\nPages inactive:                            50.\nPages speculative:                         10.\n";
        assert_eq!(parse_vm_stat_free_kib(vm_stat), Some(160 * 16));
        let df = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/disk3s5 971350180 500 123456 50% /\n";
        let cpus = |n: usize| NonZeroUsize::new(n).unwrap_or(NonZeroUsize::MIN);
        let built = sample_from(cpus(1), Some("processor\t: 0\nprocessor\t: 1\n"), Some(df));
        assert_eq!(built.cpus, cpus(2));
        assert_eq!(built.disk_free_kib, Some(123_456));
        assert_eq!(built.disk_size_kib, Some(971_350_180));
    }

    #[test]
    fn adaptive_sampling_this_host_reads_at_least_disk() {
        let sample = sample(&std::env::temp_dir());
        assert!(sample.disk_free_kib.is_some() && sample.disk_size_kib >= sample.disk_free_kib);
    }
}
