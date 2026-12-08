//! The Yi version this app was built from: `docs/ARCHITECTURE.md`'s `version:` line, which the
//! server's `initialize` answer carries. The crate's own `0.0.1` could never equal it.

use std::io::Write;

include!("../../../scripts/architecture_version.rs");

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let map = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").ok_or("CARGO_MANIFEST_DIR unset")?,
    )
    .join("../../../docs/ARCHITECTURE.md");
    let mut out = std::io::stdout();
    writeln!(out, "cargo::rerun-if-changed={}", map.display())?;
    let text = std::fs::read_to_string(&map).map_err(|e| format!("{}: {e}", map.display()))?;
    let version = architecture_version(&text)?;
    writeln!(out, "cargo::rustc-env=ARCHITECTURE_VERSION={version}")?;
    Ok(())
}
