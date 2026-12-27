use std::path::Path;
use std::sync::Arc;

use crate::session::AgentSession;
use crate::subagent::SubagentHost;
use crate::wiring::RuntimeWiring;

pub(super) fn wire_fetch(
    session: &AgentSession,
    wiring: &RuntimeWiring,
    plans_dir: &Path,
    host: &Arc<SubagentHost>,
    registry: &mut crate::kernel::HostRegistry,
    log: Arc<crate::fetch::FetchLog>,
    checkpoint_show: Arc<dyn crate::fetch::CheckpointShow>,
) -> Arc<crate::fetch::Resolver> {
    let transcripts = crate::fetch::SessionTranscripts::new(
        Arc::clone(host),
        wiring.sessions_dir.clone(),
        &wiring.cwd,
    );
    let transcripts = Arc::new(transcripts.walled_by(&wiring.wall));
    let agent = wiring.own_name();
    let mut resolver = crate::fetch::Resolver::for_child(
        wiring.cwd.clone(),
        wiring.wall.clone(),
        agent,
        session.store_handle(),
        wiring.broker.as_deref(),
    )
    .with_job_owner(session.job_owner())
    .with_plans_dir(plans_dir.to_path_buf())
    .with_log(log)
    .with_kernel_variables(wiring.kernels.clone())
    .with_transcripts(transcripts)
    .with_family_dir(wiring.family_dir())
    .with_member_trees(Arc::clone(host) as Arc<dyn crate::fetch::MemberTrees>)
    .with_home(wiring.home.clone())
    .with_screen(session.screeners())
    .with_tool_index(Arc::new(crate::tools::SessionToolIndex::new(
        session.tools_handle(),
    )));
    resolver = resolver.with_checkpoint_show(checkpoint_show);
    resolver = resolver.with_mcp_read(wiring.mcp_read.clone());
    let resolver = Arc::new(resolver);
    host.set_resolver(Arc::clone(&resolver));
    if let (Some(sessions), 0) = (&wiring.sessions_dir, wiring.depth) {
        crate::post::wire(host, sessions.join("channels"));
    }
    register_fetch(session, wiring, registry, &resolver);
    resolver
}

pub(super) fn register_fetch(
    session: &AgentSession,
    wiring: &RuntimeWiring,
    registry: &mut crate::kernel::HostRegistry,
    resolver: &Arc<crate::fetch::Resolver>,
) {
    let handler = Arc::clone(resolver);
    registry.register("fetch", move |payload| {
        let resolver = Arc::clone(&handler);
        Box::pin(async move { crate::fetch::serve(&resolver, &payload).await })
    });
    crate::history::register_grep(registry, session.store_handle(), &wiring.wall);
    if let Some(dir) = wiring.sessions_dir.clone().filter(|_| wiring.depth == 0) {
        crate::history::register(registry, dir, wiring.cwd.clone());
    }
    crate::memory::attach(
        Some(session),
        registry,
        wiring.home.clone(),
        wiring.cwd.clone(),
        wiring.depth == 0,
    );
}
