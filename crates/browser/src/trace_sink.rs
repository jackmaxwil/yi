use std::io::Write;
use std::sync::Mutex;

struct FileSink(Mutex<std::fs::File>);

impl yi_types::trace::TraceSink for FileSink {
    fn write(&self, event: &str) {
        if let Ok(mut file) = self.0.lock() {
            let _ = file.write_all(format!("{event}\n").as_bytes());
        }
    }
}

/// Appends events to the `YI_TRACE` directory on the supplied wall-clock timeline.
pub fn install_from_env(epoch_us: u64) {
    let Some(dir) = std::env::var_os("YI_TRACE").filter(|dir| !dir.is_empty()) else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let pid = std::process::id();
    let opened = std::fs::create_dir_all(&dir).and_then(|()| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(format!("{pid}.jsonl")))
    });
    let Ok(file) = opened else { return };
    yi_types::trace::install(Box::new(FileSink(Mutex::new(file))), pid, epoch_us);
}
