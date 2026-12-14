//! Incident: a simulator build is signed ad hoc, which carries no entitlements, so the Keychain
//! refused the device key (-34018) and no pairing could finish; the simulator reads this section.
use std::io::Write;

fn main() {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "cargo:rerun-if-changed=simulator.xcent");
    let simulator = std::env::var("TARGET").is_ok_and(|target| target.ends_with("-ios-sim"));
    if let (true, Ok(dir)) = (simulator, std::env::var("CARGO_MANIFEST_DIR")) {
        let section = format!("-Wl,-sectcreate,__TEXT,__entitlements,{dir}/simulator.xcent");
        let _ = writeln!(out, "cargo:rustc-link-arg-bins={section}");
    }
}
