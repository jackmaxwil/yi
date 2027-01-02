use super::{CustomApi, Duration, Engine, on_demand_in, providers, start, verb};
use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn an_engine_not_installed_or_unknown_says_what_to_run() -> TestResult {
    let scratch = Scratch::new("local-missing")?;
    let home = scratch.home()?;
    let error = start(&home, Engine::Splash, Some("a/b"), None, Duration::ZERO)
        .err()
        .ok_or("started with no install")?;
    assert!(error.contains("yi local install splash"), "{error}");
    assert!(verb(&home, "start nope").contains("no engine named `nope`"));
    Ok(())
}

/// Splash's state resumes past a reply only on Anthropic messages; llama.cpp and MLX speak chat.
#[test]
fn no_installed_engine_is_no_provider_and_splash_speaks_messages() -> TestResult {
    let scratch = Scratch::new("local-none")?;
    let home = scratch.home()?;
    assert!(providers(None, &home).is_none(), "no engine, no provider");
    assert_eq!(Engine::Splash.api(), CustomApi::AnthropicMessages);
    Ok(())
}

/// A person's own provider named `splash` that fails to list a model must not start the local
/// engine: that would spawn a process, download a model and rewrite `local.splash.model`.
#[test]
fn a_declared_provider_with_an_engine_name_is_never_started_on_demand() -> TestResult {
    let scratch = Scratch::new("local-declared")?;
    let home = scratch.home()?;
    let declared =
        serde_json::json!({"providers": {"splash": {"baseUrl": "http://192.0.2.2:9000"}}});
    std::fs::create_dir_all(home.join(".yi"))?;
    std::fs::write(home.join(".yi/config.json"), declared.to_string())?;
    assert!(
        on_demand_in(&home, "splash", "a/b").is_none(),
        "the person's provider was started"
    );
    std::fs::write(home.join(".yi/config.json"), "{}")?;
    let error = on_demand_in(&home, "splash", "a/b")
        .ok_or("an undeclared engine was not routed")?
        .err()
        .ok_or("started with no install")?;
    assert!(error.contains("yi local install splash"), "{error}");
    Ok(())
}

/// Invariant: llama.cpp pins a build only for macOS arm64, so elsewhere there is no program to fake.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod pinned {
    use super::TestResult;
    use crate::local::{
        CustomApi, Duration, Engine, Path, Providers, alive, config, providers, served, start,
        stop, verb,
    };
    use crate::scratch::Scratch;

    /// A stand-in llama-server at the pinned path: it serves `/v1/models` on the `--port` it is
    /// given, which is all `start` waits on.
    const FAKE_SERVER: &str = r#"#!/bin/sh
while [ $# -gt 0 ]; do [ "$1" = "--port" ] && port=$2; shift; done
exec python3 -c '
import http.server, json, sys
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = json.dumps({"data": [{"id": "fake/model"}]}).encode()
        self.send_response(200); self.send_header("content-length", str(len(body))); self.end_headers()
        self.wfile.write(body)
    def log_message(self, *a): pass
http.server.HTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
' "$port"
"#;

    fn llama_at(home: &Path, script: &str) -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let plugin = Engine::LlamaCpp.plugin().ok_or("no llama-cpp row")?;
        let program = plugin.program(home).ok_or("no pinned path")?;
        std::fs::create_dir_all(program.parent().ok_or("no parent")?)?;
        std::fs::write(&program, script)?;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))?;
        Ok(())
    }

    fn free_port() -> std::io::Result<u16> {
        Ok(std::net::TcpListener::bind("127.0.0.1:0")?
            .local_addr()?
            .port())
    }

    #[test]
    fn a_started_engine_serves_its_model_writes_the_config_and_stops_with_its_group() -> TestResult
    {
        let scratch = Scratch::new("local-start")?;
        let home = scratch.home()?;
        llama_at(&home, FAKE_SERVER)?;
        let port = free_port()?;
        let started = start(
            &home,
            Engine::LlamaCpp,
            Some("fake/model"),
            Some(port),
            Duration::from_secs(20),
        )?;
        assert_eq!(started.served, ["fake/model"]);
        assert_eq!(started.state(), "serving");
        let pid = started.pid.ok_or("no pid recorded")?;
        let local = config(&home);
        let engine = local.llama_cpp.ok_or("no local.llamaCpp written")?;
        assert_eq!(engine.model.as_deref(), Some("fake/model"));
        assert_eq!(engine.port, Some(port));
        assert!(
            verb(&home, "status").contains("serving"),
            "{}",
            verb(&home, "status")
        );
        assert!(stop(&home, Engine::LlamaCpp)?);
        assert!(!alive(pid), "the engine outlived its stop");
        assert!(served(port).is_empty(), "the port still answers");
        assert!(
            !stop(&home, Engine::LlamaCpp)?,
            "a second stop has nothing to stop"
        );
        Ok(())
    }

    /// Dies with the group of a program ended that only has the number an engine once had.
    #[test]
    fn a_program_with_an_old_engines_number_is_not_ended() -> TestResult {
        use std::os::unix::process::CommandExt as _;
        let scratch = Scratch::new("local-reused")?;
        let home = scratch.home()?;
        let mut other = yi_tools::command("sleep")
            .arg("20")
            .process_group(0)
            .spawn()?;
        let record = crate::local::record_path(&home, Engine::LlamaCpp);
        std::fs::create_dir_all(record.parent().ok_or("no folder")?)?;
        let engine = format!("{}\nThu Jan 1 00:00:01 1970", other.id());
        let said = serde_json::json!({"pid": other.id(), "port": 1, "model": "fake/model", "program": engine});
        std::fs::write(&record, said.to_string())?;
        let stopped = stop(&home, Engine::LlamaCpp);
        let lives = other.try_wait()?.is_none();
        other.kill()?;
        other.wait()?;
        assert!(lives, "a program that is no engine was ended");
        assert!(!stopped?);
        Ok(())
    }

    #[test]
    fn an_engine_that_exits_before_serving_names_its_own_last_words() -> TestResult {
        let scratch = Scratch::new("local-dies")?;
        let home = scratch.home()?;
        let dies = "#!/bin/sh\necho 'error: unknown model architecture: inkling2_loop'\nexit 1\n";
        llama_at(&home, dies)?;
        let error = start(
            &home,
            Engine::LlamaCpp,
            Some("x/y"),
            Some(free_port()?),
            Duration::from_secs(10),
        )
        .err()
        .ok_or("a dead engine was called ready")?;
        assert!(
            error.contains("unknown model architecture: inkling2_loop"),
            "{error}"
        );
        Ok(())
    }

    #[test]
    fn a_llama_cpp_start_with_no_model_says_what_to_run() -> TestResult {
        let scratch = Scratch::new("local-no-model")?;
        let home = scratch.home()?;
        llama_at(&home, FAKE_SERVER)?;
        let error = start(&home, Engine::LlamaCpp, None, None, Duration::ZERO)
            .err()
            .ok_or("started with no model")?;
        assert!(
            error.contains("yi local start llama-cpp <owner/repo"),
            "{error}"
        );
        Ok(())
    }

    #[test]
    fn an_installed_engine_is_a_provider_unless_the_user_declared_that_id() -> TestResult {
        let scratch = Scratch::new("local-providers")?;
        let home = scratch.home()?;
        llama_at(&home, FAKE_SERVER)?;
        let all = providers(None, &home).ok_or("no providers")?;
        let (_, llama) = all
            .iter()
            .find(|(id, _)| *id == "llama-cpp")
            .ok_or("no llama-cpp")?;
        assert_eq!(llama.base_url, "http://127.0.0.1:8741/v1");
        assert_eq!(llama.api, Some(CustomApi::OpenAiCompletions));
        assert!(llama.models.is_empty(), "its models are discovered");
        let mine: Providers = serde_json::from_value(serde_json::json!({
            "llama-cpp": {"baseUrl": "http://192.0.2.2:9000/v1"}
        }))?;
        let kept = providers(Some(&mine), &home).ok_or("no providers")?;
        let (_, llama) = kept
            .iter()
            .find(|(id, _)| *id == "llama-cpp")
            .ok_or("dropped")?;
        assert_eq!(
            llama.base_url, "http://192.0.2.2:9000/v1",
            "the user's own wins"
        );
        Ok(())
    }
}
