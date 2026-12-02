---
version: 0.1212.0
decisions: D661
issue: Refs #2515
decision: the code a tool call ran, a shell command or a notebook cell's source, is highlighted whatever `theme.toolColor` says, and the setting decides the result rows only (revises one setting deciding the command and the result together) | the owner, shown a shell command drawn in one colour under the grey default: "Always highlight" | reversible by filtering the command's grammar on `tool_color` again in `ToolCell::summary_spans` and `pycell::gutter_lines`
ledger~: TUI | every tool card is one grey tone, command and result, unless `theme.toolColor` is on, which colours every tool result: | the code a tool call ran, a shell command or a notebook cell, is highlighted in every card, and a card's result is one grey tone unless `theme.toolColor` is on, which colours every tool result:
---
A shell command is highlighted again in every tool card. The grey-by-default tool card setting turned the command's colour off along with the result's, so a call such as `$ grep -E "^FAIL" log | head` showed in one colour. The code a call ran, a shell command or a notebook cell's source, is now highlighted whatever `theme.toolColor` says. The setting still decides the result rows: grey unless it is on.

Live shell cards retain their highlighted command until its text, visible portion, style or theme changes, so spinner redraws do not parse it again.
