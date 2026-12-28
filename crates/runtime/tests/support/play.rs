//! One project in four languages, and stand-ins for its runners that print what the real ones
//! printed for it, as `fixtures/testing` keeps it.
use std::error::Error;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../runtime/tests/fixtures/testing"
);

/// Each runner's name, then what it prints for a list, for a run, and writes as its report.
const RUNNERS: [(&str, &str, &str, &str); 6] = [
    ("cargo-nextest", "nextest-list.txt", "nextest.txt", ""),
    ("cargo", "cargo-list.txt", "cargo.txt", ""),
    ("go", "go-list.txt", "go.txt", ""),
    ("python", "pytest-list.txt", "pytest.txt", "pytest.xml"),
    ("vitest", "vitest-list.json", "vitest.txt", "vitest.json"),
    ("jest", "", "jest.txt", "jest.json"),
];

pub struct Play {
    pub root: PathBuf,
    pub bin: PathBuf,
}

impl Play {
    /// The folders `kept` of the project under `dir/repo`, every runner of theirs a stand-in.
    pub fn new(dir: &Path, kept: &[&str]) -> Result<Self, Box<dyn Error>> {
        std::fs::create_dir_all(dir.join("repo"))?;
        let root = dir.join("repo").canonicalize()?;
        let text = std::fs::read_to_string(format!("{FIXTURES}/play.txt"))?;
        for part in text.split("=== ").filter(|part| !part.is_empty()) {
            let (path, text) = part.split_once('\n').ok_or("a file with no name")?;
            if kept.iter().any(|dir| path.starts_with(dir)) {
                write(&root.join(path), text)?;
            }
        }
        let play = Self {
            root,
            bin: dir.join("bin"),
        };
        for (name, list, run, report) in RUNNERS {
            let (at, under) = play.place(name);
            if !kept.contains(&under) {
                continue;
            }
            let said = |name: &str| -> Result<String, Box<dyn Error>> {
                if name.is_empty() {
                    return Ok("/dev/null".to_owned());
                }
                let text = std::fs::read_to_string(format!("{FIXTURES}/{name}"))?;
                let whole = play.root.join(under).display().to_string();
                let at = dir.join("said").join(name);
                write(&at, &text.replace("@ROOT@", &whole))?;
                Ok(at.display().to_string())
            };
            play.stand_in(
                &at,
                &format!(
                    r#"[ "$1" = nextest ] && {{ shift; exec "${{0%/*}}/cargo-nextest" "$@"; }}
for arg in "$@"; do case "$arg" in
  --junitxml=*|--outputFile*=*|--json=*) report="${{arg#*=}}";;
  list|--collect-only|-list|--list) list=1;;
esac; done
if [ "$list" ]; then cat '{list}' | tee "${{report:-/dev/null}}"; exit; fi
cat '{run}'
[ "$report" ] && cat '{report}' > "$report"
exit 1"#,
                    list = said(list)?,
                    run = said(run)?,
                    report = said(report)?
                ),
            )?;
        }
        if kept.contains(&"py") {
            write(&play.root.join("py/.venv/bin/pytest"), "")?;
        }
        Ok(play)
    }

    /// Where a runner is found, and the folder of the project it is of: Python and the scripts in the
    /// project, the others on `PATH`.
    pub fn place(&self, name: &str) -> (PathBuf, &'static str) {
        match name {
            "python" => (self.root.join("py/.venv/bin/python"), "py"),
            "vitest" => (self.root.join("js/node_modules/.bin/vitest"), "js"),
            "jest" => (self.root.join("jest/node_modules/.bin/jest"), "jest"),
            "go" => (self.bin.join(name), "go"),
            name => (self.bin.join(name), "rs"),
        }
    }

    /// From here on `name` prints the recorded `run`, writes `report` where it is asked for one,
    /// and ends with `code`. Cargo asked for names says those of the run.
    pub fn replay(
        &self,
        name: &str,
        run: &str,
        report: &str,
        code: u8,
    ) -> Result<(), Box<dyn Error>> {
        let (at, under) = self.place(name);
        let whole = self.root.join(under).display().to_string();
        let said = |name: &str| -> Result<String, Box<dyn Error>> {
            let to = self.root.with_file_name("said").join(name);
            if name.is_empty() {
                return Ok("/dev/null".to_owned());
            }
            let text = std::fs::read_to_string(format!("{FIXTURES}/{name}"))?;
            write(&to, &text.replace("@ROOT@", &whole))?;
            Ok(to.display().to_string())
        };
        let script = format!(
            r#"for arg in "$@"; do case "$arg" in
  --junitxml=*|--outputFile*=*) [ -s '{report}' ] && cat '{report}' > "${{arg#*=}}";;
  --list) sed 's/^test \(.*\) \.\.\. .*/\1: test/' '{run}'; exit;;
esac; done
cat '{run}'
exit {code}"#,
            run = said(run)?,
            report = said(report)?,
        );
        self.stand_in(&at, &script)
    }

    /// Puts `script` at `at`, each start of it a row of [`Play::ran`].
    pub fn stand_in(&self, at: &Path, script: &str) -> Result<(), Box<dyn Error>> {
        let ran = self.root.with_file_name("ran");
        let name = at.file_name().ok_or("no name")?.to_string_lossy();
        let text = format!(
            "#!/bin/sh\necho \"{name} $*\" >> '{}'\n{script}\n",
            ran.display()
        );
        write(at, &text)?;
        std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755))?;
        Ok(())
    }

    /// Every start of a runner so far, with its arguments.
    pub fn ran(&self) -> String {
        std::fs::read_to_string(self.root.with_file_name("ran")).unwrap_or_default()
    }
}

pub fn write(at: &Path, text: &str) -> Result<(), Box<dyn Error>> {
    std::fs::create_dir_all(at.parent().ok_or("no folder")?)?;
    Ok(std::fs::write(at, text)?)
}

/// Whether `pid` still runs; a killed process nobody has reaped yet does not.
pub fn alive(pid: &str) -> bool {
    if Path::new("/proc/self/stat").exists() {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        let state = stat
            .rsplit_once(") ")
            .map(|(_, rest)| rest.starts_with(['Z', 'X']));
        return state == Some(false);
    }
    let shown = yi_tools::keyless_command("ps")
        .args(["-o", "stat=", "-p", pid])
        .output();
    shown.is_ok_and(|shown| {
        let state = String::from_utf8_lossy(&shown.stdout).trim().to_owned();
        !state.is_empty() && !state.starts_with('Z')
    })
}
