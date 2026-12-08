macro_rules! in_progress_bullet {
    () => {
        "- [ ] [Precisely what was in flight immediately before this summary was requested, including the file or command being worked on]\n"
    };
}

pub const SUMMARIZATION_PROMPT: &str = concat!(
    r#"The messages above are a conversation to summarize. Create a structured context checkpoint summary that another LLM will use to continue the work.

Use this EXACT format:

## Goal
[What is the user trying to accomplish? Can be multiple items if the session covers different tasks. Cite each by the address of the user message that asked for it, from <user-messages> (e.g. user://3), and quote the user's words verbatim in quotation marks if you quote them at all; never restate them in your own words.]

## Constraints & Preferences
- [Each constraint, preference, or requirement the user stated, including security-relevant instructions and prohibitions, cited by the address of the message that stated it; verbatim in quotation marks when quoted]
- [Or "(none)" if none were mentioned]

## Progress
### Done
- [x] [Completed tasks/changes]

### In Progress
"#,
    in_progress_bullet!(),
    r#"
### Blocked
- [Issues preventing progress, if any]

## Key Decisions
- **[Decision]**: [Brief rationale]

## Next Steps
1. [Next action tied to the most recent user request, with its user:// address; do not start tangential or already-completed work]

## Critical Context
- [Errors encountered and how they were fixed, including user corrections; exact error strings belong in Values]
- [Code worth pointing to: path:line or path#TAG with a short explanation of why it matters; quote only decisive lines, not whole files]
- [User messages worth pointing to: user:// address and what it asked or changed]
- [Any other data, examples, or references needed to continue]
- [Or "(none)" if not applicable]

## Values
- [Exact values, identifiers, paths, numbers, hashes, commands and error strings that appeared in tool results and may be needed later, one per line, verbatim. A value still visible in the recent messages belongs here too: those messages will scroll out. Or "(none)"]

## Dropped
- [What this summary leaves out, one line each, and where to read it back (a user:// address or a path). Or "(none)"]

Keep each section concise, but never shorten a value in Values. Preserve exact file paths, function names, and error messages."#
);

pub const UPDATE_SUMMARIZATION_PROMPT: &str = concat!(
    r#"The messages above are NEW conversation messages to incorporate into the existing summary provided in <previous-summary> tags.

Update the existing structured summary with new information. RULES:
- PRESERVE all existing information from the previous summary
- ADD new progress, decisions, and context from the new messages
- UPDATE the Progress section: move items from "In Progress" to "Done" when completed
- UPDATE "Next Steps" based on what was accomplished
- PRESERVE exact file paths, function names, and error messages
- PRESERVE every row of Values word for word; a value is removed only when the new messages show it is wrong
- If something is no longer relevant, you may remove it

Use this EXACT format:

## Goal
[Preserve existing goals with their user:// addresses, add new ones if the task expanded, each cited by the address of the user message that asked for it; the user's words are quoted verbatim or not at all]

## Constraints & Preferences
- [Preserve existing with their addresses, add new ones discovered, including security-relevant instructions and prohibitions, each cited by its user:// address; verbatim when quoted]

## Progress
### Done
- [x] [Include previously done items AND newly completed items]

### In Progress
"#,
    in_progress_bullet!(),
    r#"
### Blocked
- [Current blockers - remove if resolved]

## Key Decisions
- **[Decision]**: [Brief rationale] (preserve all previous, add new)

## Next Steps
1. [Next action tied to the most recent user request, with its user:// address; do not start tangential or already-completed work]

## Critical Context
- [Errors encountered and how they were fixed, including user corrections; preserve earlier ones still relevant, add new ones, and keep exact error strings in Values]
- [Code worth pointing to: path:line or path#TAG with a short explanation of why it matters; quote only decisive lines, not whole files]
- [User messages worth pointing to: user:// address and what it asked or changed]
- [Preserve other context, add new if needed]

## Values
- [Every row of the previous Values, verbatim, plus new values from tool results in the new messages, one per line. A value still visible in the recent messages belongs here too: those messages will scroll out. Or "(none)"]

## Dropped
- [Keep the previous Dropped rows and add what this summary leaves out, one line each, with where to read it back (a user:// address or a path). Or "(none)"]

Keep each section concise, but never shorten a value in Values. Preserve exact file paths, function names, and error messages."#
);

pub const KERNEL_PERSIST_SUMMARY_NOTE: &str = "Note: the IPython kernel keeps running after this summary — every Python variable, import, and helper you defined stays available. The cells that defined them won't appear above, so record in the summary any names worth remembering so you reuse them instead of redefining them.";

pub fn build_summarization_prompt(
    custom_instructions: Option<&str>,
    previous_summary: Option<&str>,
) -> String {
    let mut prompt = if previous_summary.is_some() {
        UPDATE_SUMMARIZATION_PROMPT.to_owned()
    } else {
        SUMMARIZATION_PROMPT.to_owned()
    };
    if let Some(instructions) = custom_instructions {
        prompt.push_str(&format!(
            "\n\n<user-instructions>\nThe user provided these instructions for this summary. Follow them with high priority while keeping the section format above: emphasize what they ask to focus on, and preserve verbatim anything they ask to remember.\n{instructions}\n</user-instructions>"
        ));
    }
    prompt.push_str("\n\n");
    prompt.push_str(KERNEL_PERSIST_SUMMARY_NOTE);
    // The request carries the session's tools so its prefix stays the loop's (§7).
    prompt.push_str("\n\nReply with the summary as text and call no tool.");
    prompt
}
