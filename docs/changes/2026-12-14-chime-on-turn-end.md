---
decision: The chime follows the agent's end, not the console's delta of session status: it plays on the root session's `AgentEnd` event, watched or not, and the OSC 9 and OSC 99 notifications stay on their one-second away path | two earlier wiring attempts read signals that do not fire for the pane you are watching, the note queue because a focused done-unseen is rewritten to idle, then the status pair because that update is not where a finished chat is announced, while `AgentEnd` is the event the transcript and the title mark already run on | put the ping call back beside `set_session_status` and read `sound::finished` from the status pair again
raise: crate console +24, tests +2, comments +1
---
The chime was on the wrong signal twice. First it hung on the note queue, which is disarmed for the pane being watched. Then it read the console's session-status pair, `was_working && status != Working`, which looked right and still stayed silent against a live build whose daemon reported the session as running: the status update is not where a finished chat is announced.

Now it hangs on the only event that is unambiguously the end of the run: `AgentEvent::AgentEnd` for a root session, which is the same event that turns the orb from working to ready and writes the title mark. The console's chat already matches it to notice that a session has been edged since its resume, so the ping rides that branch, gated by `console.sound` and nothing else. One chime per finished run, watched or not, and the OSC 9 and OSC 99 banners keep their own one-second away path untouched.

The decision is a pure function, `sound::chime_on_agent_end(sound, event)`, and `sound::a_ping_follows_the_agent_ending` covers a silenced console, an `AgentStart` and a `TurnStart`, so only a real end pings.
