//! The sign of a test by how it stands: one drawing and one colour each, so it reads without its
//! colour, in the list of tests and beside the test in its file.

use rune::Icon;
use yd_core::reduce::benches::TestState;
use yd_core::row::Tone;

use crate::chrome::tabs::{PLAY, X};
use crate::line_icon;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sign {
    Run,
    Queued,
    Running,
    Passed,
    Failed,
    Skipped,
}

static QUEUED: Icon = line_icon!(
    "test-queued",
    r#"<circle cx="12" cy="12" r="8" stroke-dasharray="3 3.3"/>"#
);
static RUNNING: Icon = line_icon!(
    "test-running",
    r#"<circle cx="12" cy="12" r="8"/><path d="M12 4a8 8 0 0 1 0 16z" fill="currentColor"/>"#
);
static PASSED: Icon = line_icon!("test-passed", r#"<path d="M5 12.5l4.5 4.5L19 7"/>"#);
static SKIPPED: Icon = line_icon!("test-skipped", r#"<path d="M6 12h12"/>"#);

impl Sign {
    pub fn of(state: &TestState) -> Sign {
        match state {
            TestState::Idle | TestState::Other(_) => Sign::Run,
            TestState::Queued => Sign::Queued,
            TestState::Running => Sign::Running,
            TestState::Passed => Sign::Passed,
            TestState::Failed => Sign::Failed,
            TestState::Skipped => Sign::Skipped,
        }
    }

    pub fn icon(self) -> &'static Icon {
        match self {
            Sign::Run => &PLAY,
            Sign::Queued => &QUEUED,
            Sign::Running => &RUNNING,
            Sign::Passed => &PASSED,
            Sign::Failed => &X,
            Sign::Skipped => &SKIPPED,
        }
    }

    pub fn tone(self) -> Tone {
        match self {
            Sign::Run | Sign::Queued => Tone::Dim,
            Sign::Skipped => Tone::Faint,
            Sign::Running => Tone::Accent,
            Sign::Passed => Tone::Ok,
            Sign::Failed => Tone::Bad,
        }
    }
}
