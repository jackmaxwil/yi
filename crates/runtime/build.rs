include!("pack.rs");
include!("pack_file.rs");

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo::rerun-if-changed=pack.rs");
    println!("cargo::rerun-if-changed=pack_file.rs");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").ok_or("OUT_DIR unset")?);
    for dir in ["src/prompts", "src/goal/prompts"] {
        println!("cargo::rerun-if-changed={dir}");
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            let prompt = path
                .extension()
                .is_some_and(|extension| extension == "md" || extension == "json");
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if !prompt {
                continue;
            }
            pack(&path, &out, stem)?;
        }
    }
    let skills = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").ok_or("CARGO_MANIFEST_DIR unset")?,
    )
    .join("../../skills/yi");
    println!("cargo::rerun-if-changed={}", skills.display());
    let mut entries = std::fs::read_dir(&skills)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    let mut table = String::from("pub const BUNDLED_SKILL_HASHES: &[(&str, &str)] = &[\n");
    for entry in entries {
        let manifest = entry.path().join("SKILL.md");
        if !manifest.is_file() {
            continue;
        }
        let bytes = std::fs::read(&manifest)?;
        let digest = format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(&bytes));
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            return Err("a bundled skill directory is not UTF-8".into());
        };
        table.push_str(&format!(
            "    ({:?}, {:?}),\n",
            format!("{name}/SKILL.md"),
            digest
        ));
    }
    table.push_str("];\n");
    std::fs::write(out.join("bundled_skills.rs"), table)?;
    Ok(())
}
