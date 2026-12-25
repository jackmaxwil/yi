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
    /// As the three before, of a text that was edited since.
    OldPassed,
    OldFailed,
    OldSkipped,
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
    pub fn of(state: &TestState, old: bool) -> Sign {
        match state {
            TestState::Passed if old => Sign::OldPassed,
            TestState::Failed if old => Sign::OldFailed,
            TestState::Skipped if old => Sign::OldSkipped,
            TestState::Idle | TestState::Other(_) => Sign::Run,
            TestState::Queued => Sign::Queued,
            TestState::Running => Sign::Running,
            TestState::Passed => Sign::Passed,
            TestState::Failed => Sign::Failed,
            TestState::Skipped => Sign::Skipped,
        }
    }

    /// What a press does, and how the test stands for one who hears the file and sees no colour.
    pub fn label(self) -> &'static str {
        match self {
            Sign::Run => "Run this test",
            Sign::Queued => "Run this test, queued",
            Sign::Running => "Run this test, running",
            Sign::Passed => "Run this test, passed",
            Sign::Failed => "Run this test, failed",
            Sign::Skipped => "Run this test, skipped",
            Sign::OldPassed => "Run this test, passed, edited since",
            Sign::OldFailed => "Run this test, failed, edited since",
            Sign::OldSkipped => "Run this test, skipped, edited since",
        }
    }

    pub fn icon(self) -> &'static Icon {
        match self {
            Sign::Run => &PLAY,
            Sign::Queued => &QUEUED,
            Sign::Running => &RUNNING,
            Sign::Passed | Sign::OldPassed => &PASSED,
            Sign::Failed | Sign::OldFailed => &X,
            Sign::Skipped | Sign::OldSkipped => &SKIPPED,
        }
    }

    pub fn tone(self) -> Tone {
        match self {
            Sign::Run | Sign::Queued => Tone::Dim,
            Sign::Skipped | Sign::OldPassed | Sign::OldFailed | Sign::OldSkipped => Tone::Faint,
            Sign::Running => Tone::Accent,
            Sign::Passed => Tone::Ok,
            Sign::Failed => Tone::Bad,
        }
    }
}
