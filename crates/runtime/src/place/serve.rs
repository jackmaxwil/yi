//! Starting a box's `serve`: here, or on another machine over ssh.

use std::os::unix::process::CommandExt;
use std::path::Path;

use super::{BOXLITE_ON_PATH, PROGRAM, PULL, Place, Remote, random_hex, tail, text};

impl Place {
    pub(super) fn serve_local(
        &self,
        dir: &Path,
        args: &[String],
        port: u16,
        key: &str,
    ) -> Result<u32, String> {
        let home = text(&dir.join("home"));
        let mut run_args = vec!["--home".to_owned(), home.clone()];
        run_args.extend(args.iter().cloned());
        self.call(&run_args, &[], PULL)?.ok("boxlite run")?;
        let log =
            std::fs::File::create(dir.join("serve.log")).map_err(|error| error.to_string())?;
        let err = log.try_clone().map_err(|error| error.to_string())?;
        let mut command = self.program.command(&self.cwd)?;
        command
            .args(["--home", &home, "serve", "--port", &port.to_string()])
            .env("BOXLITE_SERVE_API_KEY", key)
            .stdin(std::process::Stdio::null())
            .stdout(log)
            .stderr(err)
            .process_group(0);
        let mut child = command
            .spawn()
            .map_err(|error| format!("place: {PROGRAM} serve: {error}"))?;
        let pid = child.id();
        std::thread::spawn(move || child.wait());
        Ok(pid)
    }

    /// A box on another machine: `run` and `serve` go there over ssh with the key on stdin, and an
    /// `ssh -L` forward answers here on loopback; the forward's pid is what stops with the box.
    pub(super) fn serve_remote(
        &self,
        dir: &Path,
        remote: &Remote,
        args: &[String],
        port: u16,
        key: &str,
    ) -> Result<u32, (String, Option<u32>)> {
        let fail = |error: String| (error, None);
        let remote_port =
            20000 + u16::from_str_radix(&random_hex(2).map_err(fail)?, 16).unwrap_or(0) % 40000;
        let rdir = yi_tools::quoted(&remote.dir);
        let quoted: Vec<String> = args.iter().map(|arg| yi_tools::quoted(arg)).collect();
        let script = format!(
            "read -r K && mkdir -p {rdir} && {BOXLITE_ON_PATH} --home {rdir} {} && ( BOXLITE_SERVE_API_KEY=\"$K\" nohup {BOXLITE_ON_PATH} --home {rdir} serve --port {remote_port} > {rdir}/serve.log 2>&1 < /dev/null & echo $! > {rdir}/serve.pid )",
            quoted.join(" ")
        );
        let mut command = self.program.ssh_command(&self.cwd).map_err(fail)?;
        command.arg(&remote.dest).arg(&script);
        let started = yi_tools::run_captured_until(
            command,
            Some(format!("{key}\n").into_bytes()),
            None,
            PULL,
            yi_tools::OUTPUT_CAP,
        )
        .map_err(|error| fail(format!("place: ssh {}: {error}", remote.dest)))?;
        if started.exit_code != Some(0) {
            return Err(fail(format!(
                "place: starting a box on {} exited {:?}: {}",
                remote.dest,
                started.exit_code,
                tail(&format!("{}{}", started.stdout, started.stderr))
            )));
        }
        let log = std::fs::File::create(dir.join("forward.log"))
            .map_err(|error| fail(error.to_string()))?;
        let err = log.try_clone().map_err(|error| fail(error.to_string()))?;
        let mut forward = self.program.ssh_command(&self.cwd).map_err(fail)?;
        forward
            .args(["-N", "-o", "ExitOnForwardFailure=yes", "-L"])
            .arg(format!("127.0.0.1:{port}:127.0.0.1:{remote_port}"))
            .arg(&remote.dest)
            .stdin(std::process::Stdio::null())
            .stdout(log)
            .stderr(err)
            .process_group(0);
        let mut child = forward
            .spawn()
            .map_err(|error| fail(format!("place: ssh forward: {error}")))?;
        let pid = child.id();
        std::thread::spawn(move || child.wait());
        Ok(pid)
    }
}
