---
version: 0.1151.0
issue: Closes #2437
shares: #2434 this branch edits the usage-window test in acp_protocol.rs and the status window in port.rs, not the composer code that PR changes
shares: #2424 this branch edits only the Cursor tooltip window in refresh.rs, not the Claude refresh that PR changes
shares: #2408 this branch edits only the Cursor tooltip window in refresh.rs, not the Antigravity fallback that PR changes
ledger+: rewind while a turn runs | a rewind re-applies the model and effort the session held and records them on the kept branch when the abandoned branch switched either, so the next prompt and a resume stay on the chosen model
ledger+: cursor login and models | each model's context window is read from the tooltip in the account's AvailableModels list, 200K only where none is stated
raise: crate acp +1, crate ai +18, crate runtime +54, crate tui +3, tests +171, comments +2
---
Switching model mid session now sticks. A rewind or a retry re-read the model and effort from the kept branch of the session file, so a switch made after the turn being rewound was undone and the next prompt went to the old provider. When the abandoned branch held a switch, the rewind now re-applies the model and effort the session held before it and records them on the kept branch, so a resume lands on them too. The context gauge also follows a switch: the ACP usage updates and the solo TUI status kept the window of the model the session opened with, so a 1M model showed 200K after a switch from a smaller one. Two provider fixes ride with it. Claude 4.5 to 4.7 on Anthropic got every request refused with HTTP 400 "compiled grammar is too large" because the session's tools were sent strict, so strict tools now start at Claude 4.8. Cursor-hosted models all showed the 200K placeholder, so the catalog refresh now reads the window from each model's tooltip in the account list.
