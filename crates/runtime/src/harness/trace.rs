//! Why a protected file changed, from what is already recorded: this chat's snapshots, then git's
//! last commit of it, and on the user's yes every chat of the project.

use yi_types::checkpoint::TreeSnapshot;
use yi_types::entry::Entry;
use yi_types::history::HistoryAsk;
use yi_types::message::{AgentMessage, Content};

use super::Harness;
use super::finish::Work;

const ROWS: usize = 3;

impl Harness {
    pub(super) fn cause(&self, work: &Work, path: &str) -> Option<String> {
        self.own_call(work, path).or_else(|| self.commit(path))
    }

    /// The call whose snapshot first held the file as it is now.
    fn own_call(&self, work: &Work, path: &str) -> Option<String> {
        let (trees, from, to) = work.trees.as_ref()?;
        let store = (self.wired.get()?.store)()?;
        let session = yi_session::lock_session(&store);
        let root = self.cwd.to_string_lossy();
        let shots: Vec<TreeSnapshot> =
            session.custom_records(yi_session::EntryOrder::OldestFirst, None);
        let shots: Vec<TreeSnapshot> = (shots.into_iter())
            .filter(|shot| shot.root.as_deref().is_none_or(|at| at == root))
            .collect();
        let at = |tree: &str| format!("{tree}:{path}");
        let mut names = vec![at(from.as_str()), at(to.as_str())];
        names.extend(shots.iter().map(|shot| at(&shot.tree)));
        let held = trees.objects(&names, false).ok()?;
        let id = |tree: &str| held.get(&at(tree)).map(|object| object.id.as_str());
        let (was, now) = (id(from.as_str()), id(to.as_str()));
        let shot = (shots.iter()).find(|shot| id(&shot.tree) == now && now != was)?;
        let Some(call) = &shot.call else {
            return Some(
                "changed by one of several calls of this chat that ran together".to_owned(),
            );
        };
        let title = session.entries().find_map(|entry| {
            let Entry::Message {
                message: AgentMessage::Assistant { content, .. },
                ..
            } = entry
            else {
                return None;
            };
            content.iter().find_map(|block| match block {
                Content::ToolCall {
                    id,
                    name,
                    arguments,
                    ..
                } if id == call => Some(crate::timeline::title(name, arguments, &self.cwd)),
                _ => None,
            })
        })?;
        Some(format!("changed by Yi in this chat: {title}"))
    }

    fn commit(&self, path: &str) -> Option<String> {
        let clean = crate::lane::git(&self.cwd, &["diff", "--quiet", "HEAD", "--", path]).is_ok();
        let last = ["log", "-1", "--format=%h by %an: %s", "--", path];
        let last = crate::lane::git(&self.cwd, &last).ok()?;
        (clean && !last.trim().is_empty()).then(|| format!("changed by commit {}", last.trim()))
    }

    pub(super) fn other_chats(&self, path: &str) -> Option<String> {
        let wired = self.wired.get()?;
        let stores = crate::tools::session_stores(wired.broker.as_deref());
        let list = HistoryAsk::List { after: None };
        let rows: Vec<String> = (stores.iter())
            .filter_map(|sessions| {
                crate::timeline::Timeline::new(&wired.home, sessions, &self.cwd, path).ok()
            })
            .filter_map(|timeline| timeline.answer(list.clone()).ok())
            .flat_map(|found| found.rows)
            .take(ROWS)
            .map(|row| {
                let chat = row
                    .chat
                    .as_deref()
                    .map(|chat| format!(" in the chat \"{chat}\""));
                format!("{}: {}{}", row.who(), row.title, chat.unwrap_or_default())
            })
            .collect();
        (!rows.is_empty()).then(|| format!("its last changes: {}", rows.join("; ")))
    }
}
