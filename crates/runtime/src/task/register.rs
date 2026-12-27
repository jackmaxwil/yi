//! The registrar a tool holds: yi-tools never depends on yi-runtime, so a tool registers through
//! this trait and the runtime supplies the session's store behind it.

use std::sync::Arc;

use yi_tools::task::{TaskRegistrar, TaskSink};
use yi_types::task::{TaskId, TaskKind, TaskOutcome, TaskRef};

use super::TaskStore;

struct Registrar(Arc<TaskStore>);

impl TaskRegistrar for Registrar {
    fn register(&self, kind: TaskKind, subject: &str, reference: TaskRef) -> Option<TaskId> {
        match self.0.register(kind, subject, reference) {
            Ok(id) => Some(id),
            Err(error) => {
                eprintln!("task board register: {error}");
                None
            }
        }
    }

    fn settle(&self, id: TaskId, outcome: TaskOutcome) {
        let _a_row_that_already_settled_is_left_as_it_stands = self.0.settle(&id, outcome);
    }

    fn settle_job(&self, report: &yi_tools::JobReport) {
        let _settled_once = self.0.settle_job(report);
    }
}

/// The handle a tool registers through.
pub fn sink(store: &Arc<TaskStore>) -> TaskSink {
    TaskSink::new(Arc::new(Registrar(Arc::clone(store))))
}
