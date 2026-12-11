//! The seam a tool registers the work it leaves running through: yi-tools never depends on
//! yi-runtime, so the trait speaks the yi-types shapes and the session supplies the store.

use std::sync::Arc;

use yi_types::task::{TaskId, TaskKind, TaskOutcome, TaskRef};

pub trait TaskRegistrar: Send + Sync {
    /// The row this work is registered as; `None` when the session holds no board.
    fn register(&self, kind: TaskKind, subject: &str, reference: TaskRef) -> Option<TaskId>;

    fn settle(&self, id: TaskId, outcome: TaskOutcome);

    fn settle_job(&self, report: &crate::jobs::JobReport);
}

#[derive(Clone)]
pub struct TaskSink(Arc<dyn TaskRegistrar>);

impl TaskSink {
    pub fn new(registrar: Arc<dyn TaskRegistrar>) -> Self {
        Self(registrar)
    }

    pub fn register(&self, kind: TaskKind, subject: &str, reference: TaskRef) -> Option<TaskId> {
        self.0.register(kind, subject, reference)
    }

    pub fn register_shell(&self, subject: &str, job: crate::jobs::JobId) -> Option<TaskId> {
        self.register(TaskKind::Shell, subject, TaskRef::Shell { job: job.0 })
    }

    pub fn settle(&self, id: TaskId, outcome: TaskOutcome) {
        self.0.settle(id, outcome);
    }

    pub fn settle_job(&self, report: &crate::jobs::JobReport) {
        self.0.settle_job(report);
    }
}

impl std::fmt::Debug for TaskSink {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("TaskSink")
    }
}
