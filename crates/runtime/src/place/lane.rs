//! A child's box over its lane, and the one-shot box a check runs in.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::json;

use super::{Egress, PROGRAM, Place, Program, Spec, lock, random_hex, teardown, text};
use crate::node::Image;

/// A child's box over its lane: the lane mounted at its own path, commands routed through the
/// box's `serve` by [`yi_tools::jobs::in_container`], the box gone when this drops.
pub(crate) struct LaneBox {
    place: Place,
    name: String,
}

impl std::fmt::Debug for LaneBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LaneBox({})", self.name)
    }
}

impl LaneBox {
    pub(crate) fn up(
        image: &Image,
        lane: &Path,
        name: &str,
        notice: &dyn Fn(&str),
    ) -> Result<Self, String> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or("place: no HOME to keep a box's state under")?;
        let place = Place::new(
            Program::default(),
            lane.to_path_buf(),
            &home,
            None,
            std::sync::Arc::new(|| None),
        );
        let program = place.program.resolved(lane)?;
        notice(&format!(
            "[node: starting a boxlite box of {image}: the first start of an image pulls it, and the spawn waits]"
        ));
        let spec = Spec {
            name: name.to_owned(),
            image: image.clone(),
            cpus: None,
            memory_mib: None,
            lane: true,
            env: Vec::new(),
            ports: Vec::new(),
            egress: Egress::Open,
            host: crate::node::LOCAL_HOST.to_owned(),
        };
        let dir = place.root.join(format!("{name}-{}", random_hex(4)?));
        std::fs::create_dir_all(dir.join("home"))
            .map_err(|error| format!("{}: {error}", dir.display()))?;
        super::own(&dir, name)?;
        let live = match place.start(&spec, &dir, None) {
            Ok(live) => live,
            Err((error, serve)) => {
                teardown(&place.program, &place.cwd, &dir, name, serve, None);
                return Err(error);
            }
        };
        yi_tools::jobs::register_placed_box(
            name,
            yi_tools::jobs::PlacedBox {
                program,
                port: live.port,
                key: live.key.clone(),
            },
        );
        lock(&place.boxes)?.live.insert(name.to_owned(), live);
        Ok(Self {
            place,
            name: name.to_owned(),
        })
    }
}

impl Drop for LaneBox {
    fn drop(&mut self) {
        yi_tools::jobs::unregister_placed_box(&self.name);
        let _a_box_already_gone_is_fine = self.place.down(
            &json!({"box": self.name})
                .as_object()
                .cloned()
                .unwrap_or_default(),
        );
    }
}

/// Ends the one-shot boxes that checks of hosts which are gone left in `root`.
pub(super) fn sweep_checks(program: &Program, home: &Path, root: &Path) -> Vec<String> {
    let checks = std::fs::read_dir(root.join("checks")).into_iter().flatten();
    let gone = checks.flatten().filter_map(|entry| {
        let (at, id) = (entry.path(), entry.file_name().into_string().ok()?);
        if super::owner::host_lives(home, id.rsplit_once('-')?.0) {
            return None;
        }
        let name = format!("yi-check-{id}");
        let rm = ["--home", &text(&at), "rm", "--force", &name].map(str::to_owned);
        super::run(program, home, &rm, &[], super::CALL)
            .ok()?
            .code?;
        std::fs::remove_dir_all(&at).ok()?;
        Some(format!("box {name}"))
    });
    gone.collect()
}

/// `boxlite run --rm` of `script` over `dir` in a home of its own, for a check in a tree no live
/// box mounts, and the sweep that removes the box and the home if the check is killed.
pub(crate) fn run_once(image: &Image, dir: &Path, script: &str) -> (String, String) {
    static CHECKS: AtomicU64 = AtomicU64::new(0);
    let next = CHECKS.fetch_add(1, Ordering::Relaxed);
    let base = yi_tools::plugin::home().unwrap_or_else(|| dir.to_path_buf());
    let id = format!("{}-{next}", super::owner::host(&base));
    let name = format!("yi-check-{id}");
    let home = base.join(".yi").join("place").join("checks").join(id);
    let program = Program::default()
        .resolved(dir)
        .unwrap_or_else(|_| PROGRAM.to_owned());
    let mut args: Vec<String> = [
        program.as_str(),
        "--home",
        &text(&home),
        "run",
        "--rm",
        "--name",
        &name,
    ]
    .map(str::to_owned)
    .to_vec();
    args.extend(crate::node::mount_args(dir));
    args.extend([image.as_str(), "sh", "-c", script].map(str::to_owned));
    let run: Vec<String> = args.iter().map(|arg| yi_tools::quoted(arg)).collect();
    let sweep = format!(
        "{} --home {} rm --force {name}; rm -rf {}",
        yi_tools::quoted(&program),
        yi_tools::quoted(&text(&home)),
        yi_tools::quoted(&text(&home))
    );
    (run.join(" "), sweep)
}
