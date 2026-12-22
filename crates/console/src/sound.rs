use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

use yi_types::event::AgentEvent;

const PING: &[u8] = include_bytes!("../assets/ping.wav");

const PLAYERS: &[(&str, &[&str])] = &[
    ("afplay", &[]),
    ("pw-play", &[]),
    ("paplay", &[]),
    ("aplay", &["-q"]),
];

static CURRENT: Mutex<Option<Child>> = Mutex::new(None);

fn cache_path() -> Option<PathBuf> {
    let path = std::env::temp_dir().join(format!("yi-ping-{}.wav", PING.len()));
    if std::fs::metadata(&path).is_ok_and(|meta| meta.len() == PING.len() as u64) {
        return Some(path);
    }
    std::fs::write(&path, PING).ok()?;
    Some(path)
}

/// True when the agent has finished its run on this session, which is the moment control is back
/// with the person reading, watched or not.
pub fn chime_on_agent_end(sound: bool, event: &AgentEvent) -> bool {
    sound && matches!(event, AgentEvent::AgentEnd { .. })
}

/// Plays the finished-turn chime, cutting whatever the last one left running. Silent, without a
/// word to the caller, on a machine where none of the known players will start.
#[expect(
    clippy::disallowed_methods,
    reason = "the ping is the console's own sound: it runs the player the platform ships, with no tool and no shell in between"
)]
pub fn ping() {
    let Some(path) = cache_path() else {
        return;
    };
    let Ok(mut current) = CURRENT.lock() else {
        return;
    };
    if let Some(mut child) = current.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
    for (program, args) in PLAYERS {
        let spawned = Command::new(program)
            .args(*args)
            .arg(&path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(child) = spawned {
            *current = Some(child);
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chime_is_a_whole_wav() {
        assert_eq!(&PING[..4], b"RIFF");
        assert_eq!(&PING[8..12], b"WAVE");
        assert!(
            PING.len() > 4_000,
            "a truncated chime: {} bytes",
            PING.len()
        );
    }

    #[test]
    fn every_player_is_named_once() {
        let mut seen = std::collections::BTreeSet::new();
        for (program, _) in PLAYERS {
            assert!(seen.insert(*program), "listed twice: {program}");
        }
    }

    #[test]
    fn a_ping_follows_the_agent_ending() {
        let end = AgentEvent::AgentEnd {
            messages: Vec::new(),
            reason: None,
        };
        assert!(chime_on_agent_end(true, &end));
        assert!(
            !chime_on_agent_end(false, &end),
            "a silenced console pinged"
        );
        for not_end in [AgentEvent::AgentStart, AgentEvent::TurnStart] {
            assert!(!chime_on_agent_end(true, &not_end), "pinged on {not_end:?}");
        }
    }
}
