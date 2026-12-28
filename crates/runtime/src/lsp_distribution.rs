use std::path::{Path, PathBuf};

use sha2::{Digest, Sha512};
use yi_lsp::model::LanguageRef;

const PACKAGE: &str = "typescript-language-server";
const VERSION: &str = "4.3.3";
const CAP: usize = 64 * 1024;
/// Each package and the sha512 the registry gave for it when its version was chosen, so nothing
/// the registry says later can change what is installed.
const PACKAGES: [(&str, &str); 2] = [
    (
        "typescript-language-server@4.3.3",
        "3QLj57Ru9S6zv10sa4z1pA3TIR1Rdkd04Ke0EszbO4fx5PLdlYhlC/PMxwlyxls9wrZs7wPCME1Ru0s1Gabz4Q==",
    ),
    (
        "typescript@5.9.3",
        "jl1vZzPDinLr9eUt3J/t7V6FgNEw9QjvBPdysz9KfQDD41fQrC2Y4vKQdiaUpFT4bXlb1RHhLpp8wtm6M5TgSw==",
    ),
];

pub fn managed_program(home: &Path, language: &LanguageRef) -> Option<PathBuf> {
    if !matches!(language.id(), "typescript" | "javascript")
        || language.program() != "typescript-language-server"
    {
        return None;
    }
    let path = home
        .join(".yi/lsp")
        .join(PACKAGE)
        .join(VERSION)
        .join("node_modules/.bin/typescript-language-server");
    path.is_file().then_some(path)
}

pub fn install_typescript(home: &Path) -> Result<PathBuf, String> {
    // The folder it is typed in is judged as any other, and the home folder is no project.
    let npm = yi_lsp::server::which_outside("npm", Path::new("/"));
    let npm = npm.ok_or("npm was not found on PATH, outside a project")?;
    install_npm(&npm, home, PACKAGES)
}

fn install_npm(npm: &Path, home: &Path, packages: [(&str, &str); 2]) -> Result<PathBuf, String> {
    std::fs::create_dir_all(home).map_err(|error| error.to_string())?;
    let [server, typescript] = packages.map(|package| fetch_verified(npm, home, package));
    let (server, typescript) = (server?, typescript?);
    let prefix = home.join(".yi/lsp").join(PACKAGE).join(VERSION);
    let parent = prefix
        .parent()
        .ok_or("the TypeScript prefix has no parent")?;
    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let mut staging = None;
    for nonce in 0_u32..16 {
        let candidate =
            prefix.with_file_name(format!("{VERSION}-stage-{}-{nonce}", std::process::id()));
        match std::fs::create_dir(&candidate) {
            Ok(()) => {
                staging = Some(candidate);
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    let staging = staging.ok_or("no free TypeScript installation staging directory")?;
    let staged_binary = staging.join("node_modules/.bin/typescript-language-server");
    let installed = run(
        npm,
        &[
            "install",
            "--prefix",
            &staging.to_string_lossy(),
            "--ignore-scripts",
            "--no-audit",
            "--no-fund",
            &server.to_string_lossy(),
            &typescript.to_string_lossy(),
        ],
        home,
    )
    .and_then(|_| {
        staged_binary
            .is_file()
            .then_some(())
            .ok_or("the TypeScript package installed without its executable".into())
    });
    if let Err(error) = installed {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(error);
    }
    let binary = prefix.join("node_modules/.bin/typescript-language-server");
    if prefix.exists() {
        std::fs::remove_dir_all(&prefix).map_err(|error| error.to_string())?;
    }
    if let Err(error) = std::fs::rename(&staging, &prefix) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(error.to_string());
    }
    Ok(binary)
}

fn fetch_verified(
    npm: &Path,
    home: &Path,
    (spec, sha512): (&str, &str),
) -> Result<PathBuf, String> {
    let downloads = home.join(".yi/lsp/downloads");
    std::fs::create_dir_all(&downloads).map_err(|error| error.to_string())?;
    let archive = run(
        npm,
        &[
            "pack",
            spec,
            "--pack-destination",
            &downloads.to_string_lossy(),
        ],
        &downloads,
    )?;
    // npm says the name of the archive last.
    let named = archive
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty());
    let archive = downloads.join(named.ok_or("npm pack produced no archive")?);
    let bytes = std::fs::read(&archive).map_err(|error| error.to_string())?;
    if yi_types::encoding::base64(&Sha512::digest(&bytes)) != sha512 {
        return Err("the downloaded TypeScript package failed its sha512 integrity check".into());
    }
    Ok(archive)
}

fn run(npm: &Path, args: &[&str], cwd: &Path) -> Result<String, String> {
    let mut command = yi_tools::keyless_command(npm);
    command.args(args).current_dir(cwd);
    let capture = yi_tools::run_captured_until(
        command,
        None,
        None,
        std::time::Duration::from_secs(120),
        CAP,
    )?;
    if capture.cancelled {
        return Err(format!("npm {} exceeded 120 s", args.join(" ")));
    }
    if capture.exit_code != Some(0) {
        return Err(format!(
            "npm {} failed (exit {:?}): {}",
            args.join(" "),
            capture.exit_code,
            capture.stderr.trim()
        ));
    }
    Ok(capture.stdout)
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use serde_json::Value;

    use super::*;

    #[test]
    fn a_verified_typescript_package_installs_with_scripts_disabled() -> Result<(), Box<dyn Error>>
    {
        let home = std::env::temp_dir().join(format!("yi-lsp-install-{}", std::process::id()));
        std::fs::create_dir_all(&home)?;
        let npm = home.join("npm");
        std::fs::write(&npm, "#!/bin/sh\n")?;
        let archive = home.join("typescript-language-server-4.3.3.tgz");
        std::fs::write(&archive, b"package")?;
        let sha512 = yi_types::encoding::base64(&Sha512::digest(b"package"));
        let packages = PACKAGES.map(|(spec, _)| (spec, sha512.as_str()));
        let source = format!(
            "#!/usr/bin/env python3\nimport base64,hashlib,os,sys\nlog=os.path.join(os.path.dirname(__file__),'install.json')\nif sys.argv[1]=='view':\n held=hashlib.sha512(open({archive:?},'rb').read()).digest()\n print('sha512-'+base64.b64encode(held).decode())\nelif sys.argv[1]=='pack':\n import shutil\n shutil.copyfile({archive:?}, os.path.join(sys.argv[4], {archive_name:?}))\n print({archive_name:?})\nelif sys.argv[1]=='install':\n import json\n os.makedirs(os.path.join(sys.argv[3], 'node_modules/.bin'), exist_ok=True)\n open(os.path.join(sys.argv[3], 'node_modules/.bin/typescript-language-server'), 'w').write('#!/bin/sh\\n')\n json.dump(sys.argv[1:], open(log,'w'))\n",
            archive = archive,
            archive_name = archive.file_name().unwrap_or_default().to_string_lossy()
        );
        std::fs::write(&npm, source)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&npm, std::fs::Permissions::from_mode(0o755))?;
        }
        let binary = install_npm(&npm, &home, packages)?;
        assert!(binary.is_file());
        let args: Value =
            serde_json::from_str(&std::fs::read_to_string(home.join("install.json"))?)?;
        assert!(
            args.as_array()
                .is_some_and(|args| args.iter().any(|arg| arg == "--ignore-scripts"))
        );
        assert!(
            args[2]
                .as_str()
                .is_some_and(|path| path.contains("-stage-"))
        );
        // The registry gives other bytes, and their digest with them.
        std::fs::write(&archive, b"tampered")?;
        let error = install_npm(&npm, &home, packages)
            .err()
            .ok_or("a package with the wrong bytes was accepted")?;
        assert!(
            error.contains("failed its sha512 integrity check"),
            "{error}"
        );
        assert!(
            binary.is_file(),
            "a failed install displaced the valid package"
        );
        std::fs::write(&binary, "corrupt")?;
        std::fs::write(&archive, b"package")?;
        let repaired = install_npm(&npm, &home, packages)?;
        assert_eq!(std::fs::read_to_string(repaired)?, "#!/bin/sh\n");
        Ok(())
    }

    #[test]
    fn a_custom_typescript_id_does_not_claim_the_managed_binary() -> Result<(), Box<dyn Error>> {
        let home =
            std::env::temp_dir().join(format!("yi-lsp-managed-fallback-{}", std::process::id()));
        let binary = home
            .join(".yi/lsp")
            .join(PACKAGE)
            .join(VERSION)
            .join("node_modules/.bin/typescript-language-server");
        std::fs::create_dir_all(binary.parent().ok_or("binary has no parent")?)?;
        std::fs::write(&binary, "#!/bin/sh\n")?;
        let custom = LanguageRef::Custom(std::sync::Arc::new(yi_lsp::model::CustomLanguage {
            server: "custom".to_owned(),
            language: "TypeScript".to_owned(),
            id: "typescript".to_owned(),
            quiescent: false,
            saves: false,
            extensions: vec!["ts".to_owned()],
            program: "not-typescript-language-server".to_owned(),
            args: Vec::new(),
            inherit: Vec::new(),
            offline: Vec::new(),
            options: None,
            restricted_options: None,
            convenient_options: None,
        }));
        assert_eq!(managed_program(&home, &custom), None);
        let builtin = yi_lsp::registry::LANGUAGES
            .iter()
            .find(|language| language.id == "typescript")
            .map(LanguageRef::Builtin)
            .ok_or("the TypeScript builtin is missing")?;
        assert_eq!(managed_program(&home, &builtin), Some(binary));
        Ok(())
    }
}
