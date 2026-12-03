use yi_runtime::goal::chase::{Chase, REPROMPTS, Release, Released, Step};

use yi_types::ask_close::{AskLine, FinalKind};
use yi_types::telemetry::ErrorClass;

use super::ask::{Outcome, Screen, refuse, stream};

const EXIT_RED: i32 = 4;

pub(super) fn probe_only(args: &crate::Args) -> i32 {
    if args.faux.is_some() {
        yi_runtime::lane::forbid_fetch();
    }
    let lane = match crate::claim_lane(args, crate::home(), None) {
        Ok((lane, _pool)) => lane,
        Err(message) => {
            let message = format!("lane: {message}");
            return refuse(args.json, 1, &ErrorClass::RefusalLane, &message);
        }
    };
    let dir = crate::work_dir(lane.as_ref().map(|lane| lane.path().to_path_buf()), args);
    let mut probed = args.check.iter();
    match probed.find_map(|check| yi_runtime::goal::probe(check, &dir)) {
        None => 0,
        Some(refusal) => refuse(args.json, 2, &ErrorClass::RefusalConfig, &refusal),
    }
}

/// Re-prompts the same session with a red check's evidence until it passes, the run ends, or
/// the cap is reached; every ending prints one row and one `check` line.
pub(super) async fn chase(screen: &Screen<'_>, chase: &mut Chase, first: Outcome) -> Outcome {
    let mut run = first;
    let mut ended = end_of(&run);
    let released = loop {
        let prompt = match chase.after(ended.take()).await {
            Step::Release(released) => break released,
            Step::Reprompt(prompt) => prompt,
        };
        if chase.reprompts() == 1 {
            eprintln!(
                "[check `{}` is red; re-prompting the same session with its evidence, up to {REPROMPTS} times]",
                chase.commands().join("`, `")
            );
        }
        if screen.session.prompt_message(*prompt).is_err() {
            ended = Some(name(&run.line.kind));
            continue;
        }
        run = stream(screen).await;
        ended = end_of(&run);
    };
    report(&released, screen.modes.json);
    Outcome {
        code: release_code(released.release, run.code),
        line: run.line,
    }
}
fn end_of(run: &Outcome) -> Option<String> {
    (run.code != 0 || run.line.kind != FinalKind::Stop).then(|| name(&run.line.kind))
}

fn release_code(release: Release, run_code: i32) -> i32 {
    match release {
        Release::Green => run_code,
        Release::Ended if run_code != 0 => run_code,
        Release::Cap
        | Release::Deadline
        | Release::Ended
        | Release::Spawn
        | Release::Timeout
        | Release::Unstopped => EXIT_RED,
    }
}

fn report(released: &Released, json: bool) {
    let named = released.commands.join("`, `");
    let (reds, reprompts) = (released.reds, released.reprompts);
    let first = released.line().evidence;
    let row = match released.release {
        Release::Green => {
            format!("[check `{named}` green after {reprompts} re-prompt(s); {reds} red run(s)]")
        }
        Release::Cap => format!(
            "[check `{named}` released red: {reds} red runs, {reprompts} re-prompts (cap {REPROMPTS})]"
        ),
        Release::Deadline => format!(
            "[check `{named}` released red: no time left before the deadline reserve; {reds} red run(s), {reprompts} re-prompt(s)]"
        ),
        Release::Ended => format!(
            "[check `{named}` released red: the run ended on `{}`; {reds} red run(s), {reprompts} re-prompt(s)]",
            released.ended
        ),
        Release::Spawn => format!("[check `{named}` released red: it could not spawn; {first}]"),
        Release::Timeout => format!("[check `{named}` released red: it timed out; {first}]"),
        Release::Unstopped => format!("[check `{named}` released red: {first}]"),
    };
    eprintln!("{row}");
    if json {
        crate::print_json(serde_json::to_string(&AskLine::Check(released.line())));
    }
}

fn name(kind: &FinalKind) -> String {
    let quoted = serde_json::to_string(kind).unwrap_or_default();
    quoted.trim_matches('"').to_owned()
}

#[cfg(test)]
mod tests {
    use yi_runtime::goal::chase::Release;

    #[test]
    fn only_green_can_keep_a_success_exit() {
        assert_eq!(super::release_code(Release::Green, 0), 0);
        assert_eq!(super::release_code(Release::Deadline, 0), super::EXIT_RED);
    }
}
