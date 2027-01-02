use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Busy {
    pub count: usize,
    pub limit: usize,
    pub retry_after_ms: u64,
}

#[derive(Default)]
pub struct Permits {
    owners: BTreeMap<String, String>,
}

impl Permits {
    pub fn acquire(&mut self, owner: String, root: String, limit: usize) -> Result<(), Busy> {
        if self.owners.contains_key(&owner) {
            return Ok(());
        }
        let limit = limit.max(1);
        if self.owners.len() >= limit {
            return Err(Busy {
                count: self.owners.len(),
                limit,
                retry_after_ms: 50,
            });
        }
        self.owners.insert(owner, root);
        Ok(())
    }

    pub fn release(&mut self, owner: &str) -> bool {
        self.owners.remove(owner).is_some()
    }

    pub fn release_root(&mut self, root: &str) -> usize {
        let before = self.owners.len();
        self.owners.retain(|_, held| held != root);
        before.saturating_sub(self.owners.len())
    }

    /// Drops every permit of a process not in `serving`; an owner's name begins with its process:
    /// a worker spells its folders its own way, and a lane's is not the worker's.
    pub fn keep_processes(&mut self, serving: &[u32]) {
        self.owners.retain(|owner, _| {
            let pid = (owner.strip_prefix("lsp:"))
                .and_then(|rest| rest.split_once(':')?.0.parse::<u32>().ok());
            pid.is_none_or(|pid| serving.contains(&pid))
        });
    }

    pub fn len(&self) -> usize {
        self.owners.len()
    }

    pub fn is_empty(&self) -> bool {
        self.owners.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_permit_is_bounded_idempotent_and_released_by_owner_or_root() {
        let mut permits = Permits::default();
        permits.acquire("a".into(), "/a".into(), 1).unwrap_or(());
        assert!(permits.acquire("a".into(), "/a".into(), 1).is_ok());
        let busy = permits
            .acquire("b".into(), "/b".into(), 1)
            .err()
            .unwrap_or(Busy {
                count: 0,
                limit: 0,
                retry_after_ms: 0,
            });
        assert_eq!(busy.count, 1);
        assert_eq!(busy.retry_after_ms, 50);
        assert!(permits.release("a"));
        assert!(!permits.release("a"));
        permits.acquire("b".into(), "/b".into(), 1).unwrap_or(());
        permits.acquire("c".into(), "/b".into(), 2).unwrap_or(());
        assert_eq!(permits.release_root("/b"), 2);
        for owner in ["lsp:12:1", "lsp:12:2", "lsp:123:1"] {
            assert!(permits.acquire(owner.into(), "/lane".into(), 8).is_ok());
        }
        permits.keep_processes(&[123]);
        assert_eq!(
            permits.len(),
            1,
            "another worker lost its permit, or this one kept its own"
        );
        assert!(permits.release("lsp:123:1"));
        assert!(permits.is_empty());
    }
}
