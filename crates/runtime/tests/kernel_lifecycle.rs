use std::sync::{Arc, Mutex};
use std::time::Duration;

use yi_runtime::kernel::lifecycle::{CLEANUP_AFTER, Loses, RECLAIM_AFTER, chosen};
use yi_runtime::{HostRegistry, KernelService, KernelServiceOptions};
use yi_tools::CancelFlag;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const MIN: Duration = Duration::from_secs(60);

#[test]
fn cleanup_takes_only_kernels_idle_past_it_with_a_whole_save() {
    let idle = [
        Some((CLEANUP_AFTER, Loses::Nothing)),
        Some((CLEANUP_AFTER.saturating_mul(6), Loses::Names)),
        Some((CLEANUP_AFTER.saturating_sub(MIN), Loses::Nothing)),
        None,
    ];
    assert_eq!(
        chosen(&idle, false),
        [0],
        "a lossy or recent kernel was cleaned up"
    );
}

#[test]
fn a_short_host_takes_one_more_whole_before_lossy_then_the_longest_idle() {
    let idle = [
        Some((MIN.saturating_mul(9), Loses::Names)),
        Some((MIN.saturating_mul(2), Loses::Nothing)),
        Some((MIN.saturating_mul(3), Loses::Nothing)),
        Some((
            RECLAIM_AFTER.saturating_sub(Duration::from_secs(1)),
            Loses::Nothing,
        )),
        None,
    ];
    assert_eq!(
        chosen(&idle, true),
        [2],
        "the whole save idle longest goes first"
    );
    let lossy_only = [
        Some((MIN.saturating_mul(2), Loses::Names)),
        Some((MIN.saturating_mul(5), Loses::Names)),
    ];
    assert_eq!(
        chosen(&lossy_only, true),
        [1],
        "with only lossy kernels, the oldest goes"
    );
    let served = [
        Some((CLEANUP_AFTER.saturating_mul(6), Loses::Programs)),
        Some((MIN.saturating_mul(2), Loses::Names)),
    ];
    assert_eq!(
        (chosen(&served, false), chosen(&served, true)),
        (vec![], vec![1]),
        "a kernel whose program still runs went before one that loses a name"
    );
    let fresh = [
        Some((
            RECLAIM_AFTER.saturating_sub(Duration::from_secs(1)),
            Loses::Names,
        )),
        None,
    ];
    assert!(
        chosen(&fresh, true).is_empty(),
        "a kernel between two cells was reclaimed"
    );
}

fn stdout_of(output: &yi_tools::ToolOutput) -> &str {
    let stdout = output.result.details.get("stdout");
    stdout
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "tier-2 journey: `just journeys`"]
async fn a_kernel_put_to_sleep_boots_again_from_its_save() -> TestResult {
    let dir = std::env::temp_dir().join(format!("yi-kernel-sleep-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let restored: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = Arc::clone(&restored);
    let service = Arc::new(KernelService::new(KernelServiceOptions {
        cwd: std::env::temp_dir(),
        home: std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_default(),
        session_dir: Some(dir.clone()),
        family_dir: None,
        host: Arc::new(HostRegistry::default()),
        on_restore: Some(Arc::new(move |notice| {
            if let Ok(mut seen) = seen.lock() {
                seen.push(notice.to_owned());
            }
        })),
        on_boot: None,
        sandbox: None,
        snapshot_key: None,
        per_session_state: false,
        cell_ceiling: None,
    }));
    let never: CancelFlag = Arc::new(|| false);
    service.execute_user_cell("kept = 41", &never).await;
    let running = Arc::clone(&service);
    let cell = tokio::spawn(async move {
        let never: CancelFlag = Arc::new(|| false);
        running
            .execute_user_cell("import time; time.sleep(3)", &never)
            .await
    });
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(
        !service.sleep_if(Duration::ZERO, true).await,
        "a running cell's kernel went to sleep"
    );
    cell.await?;
    assert!(
        service.sleep_if(Duration::ZERO, true).await,
        "an idle kernel stayed awake"
    );
    assert!(
        !service.awake(),
        "a kernel put to sleep still counts as awake"
    );
    let next = service.execute_user_cell("print(kept + 1)", &never).await;
    assert_eq!(
        stdout_of(&next).trim(),
        "42",
        "the variable did not come back: {next:?}"
    );
    let restored = restored.lock().map_err(|_| "poisoned")?.clone();
    assert!(
        restored
            .iter()
            .any(|notice| notice.contains("again: kept,")),
        "the model was not told: {restored:?}"
    );
    service.dispose().await;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
