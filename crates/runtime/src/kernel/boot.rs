//! One kernel's start: its place on the node, its process, the save it revives and its first cell.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use yi_kernel::client::{ExecuteOptions, KernelManager, KernelOptions};
use yi_tools::CancelFlag;

use super::KernelService;
use crate::kernel_bootstrap::{
    provenance, restore_notice_text, rlm_bootstrap_code, set_save_aside, take_unsaved,
};

/// A save of the largest size reads back in seconds; one that takes longer never comes back.
const RESTORE_LIMIT: Duration = Duration::from_secs(120);

/// What a boot needs of the kernel it replaces and of the session it is for.
pub(super) struct Boot {
    pub(super) snapshot: Option<yi_kernel::client::KernelSnapshotConfig>,
    pub(super) wrap: Option<(String, Vec<String>)>,
    pub(super) state: Option<PathBuf>,
    pub(super) profile: Option<yi_tools::Sandbox>,
    /// Why the kernel before this one is gone, when nobody ended it.
    pub(super) died: Option<String>,
}

impl KernelService {
    /// One kernel from nothing to its first cell. `made` holds each process begun, so that whoever
    /// drops this half way can end it.
    pub(super) async fn boot(
        &self,
        boot: Boot,
        cancelled: &CancelFlag,
        made: &Mutex<Option<Arc<KernelManager>>>,
    ) -> Result<Arc<KernelManager>, String> {
        let Boot {
            snapshot,
            wrap,
            state,
            profile,
            died,
        } = boot;
        let saved_at = (snapshot.as_ref())
            .and_then(|config| config.path.metadata().ok())
            .filter(std::fs::Metadata::is_file)
            .map(|save| save.modified().ok());
        let booting = crate::kernel_bootstrap::Booting::new(self.options.on_boot.clone());
        let holder = format!(
            "pid {} in {}",
            std::process::id(),
            self.options.cwd.display()
        );
        let (home, family) = (&self.options.home, self.options.family_dir.as_deref());
        let progress = booting.progress();
        let admitted = crate::node::admit(home, &holder, family, &*progress, cancelled).await?;
        // Incident: Landlock grants only paths that exist as the profile is built, so a first boot
        // wrapped before its venv and connection dir existed could not exec its own python.
        let (python, wrap) = match wrap {
            Some(_) => {
                let python = crate::kernel_bootstrap::venv_python(home, progress).await?;
                // Incident: a link left at the kernel's own connection directory failed the whole
                // boot; unlinking the link (never its target) makes the directory afresh instead.
                if self.connection_dir.is_symlink() {
                    let _ = std::fs::remove_file(&self.connection_dir);
                }
                yi_tools::private_dir(&self.connection_dir).map_err(|error| error.to_string())?;
                (
                    Some(python),
                    self.kernel_wrap(profile.as_ref(), state.as_deref()),
                )
            }
            None => (None, None),
        };
        let mut env = self.kernel_env(state.as_deref(), wrap.is_some());
        env.extend(self.egress_env(wrap.is_some())?);
        let options = |snapshot| KernelOptions {
            python: python.clone(),
            cwd: Some(self.options.cwd.clone()),
            env: env.clone(),
            username: "yi".to_owned(),
            home: self.options.home.clone(),
            runtime_source_dir: yi_kernel::bootstrap::default_runtime_source_dir(),
            host: Some(Arc::clone(&self.options.host)),
            on_progress: Some(booting.progress()),
            snapshot,
            wrap: wrap.clone(),
            connection_dir: Some(self.connection_dir.clone()),
        };
        let node = Arc::new(admitted.slot);
        // Each process a start takes has the machine's slot and a row of its own.
        let make = || -> Result<_, String> {
            let manager = Arc::new(KernelManager::new(options(snapshot.clone()))?);
            let (node, since) = (Arc::clone(&node), yi_tools::runs::now());
            manager
                .hold_until_exit(move |pid| (node, yi_tools::runs::started("kernel", pid, since)));
            *made.lock().map_err(|error| error.to_string())? = Some(Arc::clone(&manager));
            Ok(manager)
        };
        let mut manager = make()?;
        self.tell(admitted.waited);
        manager.start().await?;
        // Revive before the bootstrap cell, so the bootstrap overwrites live
        // handles (rlm, skills) on top of anything restored.
        let mut pending_restore = None;
        self.tell(snapshot.as_ref().and_then(|save| take_unsaved(&save.path)));
        if let Some((save, saved_at)) = snapshot.as_ref().zip(saved_at) {
            let mut restored = tokio::time::timeout(RESTORE_LIMIT, manager.restore_state()).await;
            let mut late = restored.is_err();
            let mut revived = restored.ok().flatten();
            // The system kills for memory, which may be there the next time; twice is the save.
            if revived.is_none() && manager.exit_signal() == Some(9) {
                manager = make()?;
                manager.start().await?;
                restored = tokio::time::timeout(RESTORE_LIMIT, manager.restore_state()).await;
                late = restored.is_err();
                revived = restored.ok().flatten();
            }
            if late || revived.is_none() && manager.exited() {
                let fault = if late {
                    manager.abandon();
                    format!("was not restored within {} s", RESTORE_LIMIT.as_secs())
                } else {
                    "ended Python as it was restored".to_owned()
                };
                self.tell([set_save_aside(&save.path, &fault)?]);
                manager = make()?;
                manager.start().await?;
            }
            let from = provenance(died.as_deref(), saved_at);
            pending_restore = Some((revived.unwrap_or_default(), from));
        } else if let Some(died) = died {
            self.tell([format!(
                "[The IPython kernel is new and empty: {died}, and nothing of it was saved]"
            )]);
        }
        let imports: Vec<&str> = yi_kernel::bootstrap::PYTHON_SKILLS
            .iter()
            .map(|(import_name, _)| *import_name)
            .collect();
        let booting = yi_types::trace::span("kernel.bootstrap_cell");
        let bootstrap = manager
            .execute(&rlm_bootstrap_code(&imports), ExecuteOptions::default())
            .await
            .map_err(|error| error.to_string())?;
        drop(booting);
        if bootstrap.status != yi_types::kernel::ExecuteStatus::Ok {
            let mut details = bootstrap.stderr;
            if let Some(error) = bootstrap.error {
                if !details.is_empty() {
                    details.push('\n');
                }
                details.push_str(&error.traceback.join("\n"));
            }
            return Err(format!(
                "Failed to initialize rlm runtime in the IPython kernel:\n{details}"
            ));
        }
        // Only tell the model what was revived once the kernel is actually
        // usable — a restore notice must never outlive a failed bootstrap.
        if let (Some((restore, from)), Some(on_restore)) =
            (pending_restore, &self.options.on_restore)
        {
            on_restore(&restore_notice_text(&restore, &from));
        }
        if self.surface.lock().is_ok_and(|table| table.is_none())
            && let Ok(table) = manager
                .execute(
                    crate::kernel_bootstrap::SURFACE_CODE,
                    ExecuteOptions::default(),
                )
                .await
            && let Ok(mut slot) = self.surface.lock()
        {
            *slot = Some(table.stdout.trim_end().to_owned()).filter(|table| !table.is_empty());
        }
        Ok(manager)
    }
}
