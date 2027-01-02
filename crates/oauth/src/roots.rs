use ureq::rustls::RootCertStore;
use ureq::rustls::pki_types::CertificateDer;
use ureq::rustls::pki_types::pem::PemObject;

/// The tool that reads and writes the person's own keychain; a test names a stand-in for it.
#[must_use]
pub fn security_tool() -> std::path::PathBuf {
    std::env::var_os("YI_SECURITY_CLI").map_or_else(|| "/usr/bin/security".into(), Into::into)
}

pub fn keychain_pem(path: &str) -> Result<Vec<u8>, String> {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        Err("no keychain".to_owned())
    }
    #[cfg(target_os = "macos")]
    {
        #[expect(
            clippy::disallowed_methods,
            reason = "the keychain is what the handshake verifies against"
        )]
        let output = std::process::Command::new("security")
            .args(["find-certificate", "-a", "-p", path])
            .output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned());
        }
        Ok(output.stdout)
    }
}

/// System trust-store PEM for the cursor handshake and the update fetch: the macOS
/// SystemRootCertificates keychain, or the Linux CA bundle file.
pub fn system_pem() -> Result<Vec<u8>, String> {
    if let Some(bundle) = std::env::var_os("SSL_CERT_FILE")
        && let Ok(pem) = std::fs::read(bundle)
    {
        return Ok(pem);
    }
    if cfg!(target_os = "macos") {
        // Incident: every Cursor connection ran `security`; the system's roots change with the OS.
        static SYSTEM: std::sync::Mutex<Option<Vec<u8>>> = std::sync::Mutex::new(None);
        let mut held = (SYSTEM.lock()).unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(pem) = &*held {
            return Ok(pem.clone());
        }
        let pem = keychain_pem("/System/Library/Keychains/SystemRootCertificates.keychain")?;
        return Ok(held.insert(pem).clone());
    }
    std::fs::read("/etc/ssl/certs/ca-certificates.crt")
        .or_else(|_| std::fs::read("/etc/ssl/cert.pem"))
        .map_err(|error| error.to_string())
}

/// PEM trust anchors as a rustls root store; an empty parse is a refusal, never a
/// connection that verifies nothing.
pub fn root_store(pem: &[u8]) -> Result<RootCertStore, String> {
    let ders = CertificateDer::pem_slice_iter(pem)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    let mut roots = RootCertStore::empty();
    let (valid, _) = roots.add_parsable_certificates(ders);
    if valid == 0 {
        return Err("the trust store holds no certificates".to_owned());
    }
    Ok(roots)
}

#[cfg(test)]
#[cfg(target_os = "macos")]
mod tests {
    use std::error::Error;
    use std::os::unix::fs::PermissionsExt;

    /// Dies with a `security` run for every connection. The test runs itself again, with a
    /// stand-in `security` first on PATH that counts its runs, since a process cannot set its own.
    #[test]
    fn the_system_roots_are_looked_up_once_a_process() -> Result<(), Box<dyn Error>> {
        const COUNT: &str = "ROOTS_LOOKUP_COUNT";
        if std::env::var_os(COUNT).is_some() {
            let lookups: Vec<_> = (0..4)
                .map(|_| crate::threads::spawn(super::system_pem))
                .collect();
            for lookup in lookups {
                assert_eq!(lookup.join().map_err(|_| "a lookup panicked")??, b"pem\n");
            }
            return Ok(());
        }
        let dir = std::env::temp_dir().join(format!("yi-roots-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let (stand_in, count) = (dir.join("security"), dir.join("count"));
        std::fs::write(
            &stand_in,
            format!("#!/bin/sh\necho x >> \"${COUNT}\"\necho pem\n"),
        )?;
        std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755))?;
        #[expect(
            clippy::disallowed_methods,
            reason = "the lookup under test is a spawn that PATH decides"
        )]
        let ran = std::process::Command::new(std::env::current_exe()?)
            .args(["the_system_roots_are_looked_up_once_a_process"])
            .env("PATH", format!("{}:/usr/bin:/bin", dir.display()))
            .env(COUNT, &count)
            .env_remove("SSL_CERT_FILE")
            .output()?;
        let runs = std::fs::read_to_string(&count);
        std::fs::remove_dir_all(&dir)?;
        assert!(ran.status.success(), "{ran:?}");
        assert_eq!(runs?, "x\n");
        Ok(())
    }
}
