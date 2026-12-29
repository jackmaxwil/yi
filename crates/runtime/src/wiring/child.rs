use std::path::Path;
use std::sync::Arc;

use crate::session::AgentSession;
use crate::subagent::{ChildBuild, ChildFactory};
use crate::wiring::{RuntimeWiring, attach_runtime};
/// A child is a fresh session with its own extensions and cwd, on its family's stream (D314).
pub(crate) fn child_factory(
    wiring: RuntimeWiring,
    screen: crate::classifier::Screeners,
) -> Arc<ChildFactory> {
    Arc::new(move |build: ChildBuild<'_>| {
        let provider = Arc::new(
            wiring
                .provider
                .for_child_with_subagent(Some(build.link.child_name.clone())),
        );
        let child_cwd = build
            .cwd
            .map_or_else(|| wiring.cwd.clone(), Path::to_path_buf);
        let below = RuntimeWiring {
            lsp: None,
            broker: child_broker(&wiring, &build.wall, &child_cwd, &build.link.child_name),
            depth: wiring.depth.saturating_add(1),
            rlm_dir: build.session_dir.to_path_buf(),
            family_dir: Some(wiring.family_dir()),
            cwd: child_cwd.clone(),
            parent_link: Some(build.link.clone()),
            wall: build.wall.clone(),
            deadline: build.deadline,
            kernel_prewarm: wiring.kernel_prewarm && build.reader.is_none(),
            provider: Arc::clone(&provider),
            ..wiring.clone()
        };
        if let Some(reader) = build.reader.clone().filter(|_| !build.link.supervises) {
            let rules = crate::rules::discover_armed(&child_cwd, &wiring.home).rules;
            let rules = Some(Arc::new(crate::rules::RuleEngine::new(rules)));
            let kernel = |child: &AgentSession| Some(crate::wiring::worker_ipython(child, &below));
            let child = crate::subagent::reader::session(
                provider,
                build,
                &reader,
                (|| (wiring.tools)(), kernel),
                (child_cwd, &wiring.home),
                below.broker.clone(),
                rules,
            );
            screen.hand_down(&child.screeners(), crate::classifier::journal(&child));
            return Ok(child);
        }
        if build.link.supervises {
            return Ok(supervisor(build, below, provider, &screen));
        }
        let mut child = AgentSession::new(
            crate::session::SessionConfig {
                system_prompt: wiring.system_prompt.clone(),
                model: build.model,
                thinking_level: build.thinking,
                tool_execution: wiring.tool_execution,
            },
            Arc::clone(&provider),
        );
        child.install_extensions(crate::ext::install(crate::ext::ExtOptions {
            cwd: child_cwd.clone(),
            home: wiring.home.clone(),
            mode: wiring
                .broker
                .as_ref()
                .map_or(yi_permission::PermissionMode::Auto, |broker| broker.mode()),
            user_system: String::new(),
            schema_instruction: None,
            context_window: child.model().usable_context_window(),
            global_skills: Vec::new(),
            pointer: Some(crate::skills::child_pointer(&build.link)),
            source: None,
            can_delegate: wiring.depth.saturating_add(1) < wiring.max_depth,
        }));
        screen.hand_down(&child.screeners(), crate::classifier::journal(&child));
        let host = attach_runtime(&mut child, below);
        host.set_grant(child.wall(), build.tokens);
        Ok(child)
    })
}

/// A supervisor is a full session cut down to three tools, with one more level under it.
fn supervisor(
    build: ChildBuild<'_>,
    below: RuntimeWiring,
    provider: Arc<crate::provider::ProviderStream>,
    screen: &crate::classifier::Screeners,
) -> AgentSession {
    use crate::subagent::reader::{SUPERVISOR, supervised_cap};
    let pointer = crate::skills::child_pointer(&build.link);
    let mut child = AgentSession::new(
        crate::session::SessionConfig {
            system_prompt: format!("{}\n\n{pointer}", SUPERVISOR.as_str()),
            model: build.model,
            thinking_level: build.thinking,
            tool_execution: below.tool_execution,
        },
        provider,
    );
    if let Some(reader) = &build.reader {
        child.set_turn_cap(reader.turns);
        child.set_request_shape(crate::session::RequestShape {
            schema: reader.schema.clone(),
            shared_through: reader.shared_through,
        });
    }
    screen.hand_down(&child.screeners(), crate::classifier::journal(&child));
    let max_depth = supervised_cap(below.max_depth);
    let host = attach_runtime(
        &mut child,
        RuntimeWiring {
            lsp: None,
            max_depth,
            ..below
        },
    );
    host.set_grant(child.wall(), build.tokens);
    let _set_once = build.family.set(Arc::downgrade(&host));
    child
}

/// Rules flow down only: a child's broker starts from a copy of its parent's (#600).
fn child_broker(
    wiring: &RuntimeWiring,
    wall: &crate::wall::Wall,
    cwd: &Path,
    name: &str,
) -> Option<Arc<crate::permission::PermissionBroker>> {
    (wiring.broker.as_ref()).map(|broker| {
        let child = broker.for_child(wall, cwd);
        child.set_agent(name.to_owned());
        Arc::new(child)
    })
}
