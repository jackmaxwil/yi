# Console keys

`yi` starts a daemon (`yi serve`) on `~/.yi/daemon.sock` if none is listening and
opens the workspace over it. The daemon owns every session and its worker; the
console renders. Sessions keep running while no console is attached.

Two ways out:

| keys | what happens |
|---|---|
| `⌥q` (or `ctrl+b q`, `/quit`, `ctrl+c` `ctrl+c`) | the console closes; the daemon and its sessions keep running (`ctrl+c` warns on the first press) |
| palette (`⌥/`): `stop the daemon and quit` | stops the daemon and every worker, then quits |

A console attached to a daemon from an older build says so in the pane: stop the
daemon from the palette (`⌥/` → `stop the daemon and quit`) and run `yi` again.

## The workspace

The rail on the left lists sessions newest first: a slot number, the session's
avatar, its state, and in the full sidebar (`⌥b` cycles rail → full → hidden) its
name and age. Over kitty or Ghostty the avatar is an identicon drawn from the
session id; everywhere else it is the same two initials on the same colour. The
session in front wears a tinted row.

| keys | |
|---|---|
| `⌥1..9` | resume that rail slot into the focused pane |
| `⌥n` | new session in the focused pane |
| `⌥⇧n` | new session in a worktree, a project or a folder picked in the palette (`in path`) |
| `⌥⇧a` | add another chat to the prompt, picked in the palette (`attach name`) |
| `⌥v` `⌥s` `⌥x` `⌥z` | split right, split down, close, zoom |
| `⌥←→↑↓` | move focus between panes (solo child focus when there is one pane) |
| `⌥t` `⌥]` `⌥[` `ctrl+b 1..9` | tabs |
| `⌥/` | palette: `in path` starts a chat there, `e path` opens an editor pane, `md path`, `diff path`, `nb` |
| `⌥⇧j` `⌥g` `⌥y` | notebook pane, diff pane for the focused session, a terminal pane in its directory (a focused terminal keeps only ⌘ chords, `⌥←→↑↓` and `ctrl+b`) |
| `↵` in the diff pane | a cursor on the changed lines; `↵` again comments on that line, and the comment goes out with the next prompt |
| `⌥⇧f` | the lists pane beside the chat: findings, the last turn's trace, logs (`s` next list, `↵` opens a row, `a` attaches it to the prompt) |
| `Tab` | sidebar ↔ panes |
| `ctrl+b` | prefix for terminals that eat alt |
| `⌘P` `⌘⇧N` `⌘\` `⌘⇧\` `⌘X` `⌘⇧M` | over kitty or Ghostty: palette, new session, split right, split down, close, zoom |
| `⌘I` `⌘⇧R` `⌘Y` `⌘O` `⌘B` `⌘⇧O` `⌘/` | notebook, review, terminal, open a file, sidebar, new tab, all keys |
| `⌘S` `⌘⇧L` `⌘U` `⌘⇧U` | in an editor pane: save, find, undo, redo (`⌘U` `⌘⇧U` also in a chat draft) |
| `⌥i` `⌥o` `⌥u` `⌥r` `⌥.` | in an editor pane, about the name at the cursor: what it is, its definition, its references, rename, quick fix |
| `⌥a` `⌥m` `ctrl+space` `⌥c` | in an editor pane: outline of the file, a symbol by name, completions, the menu of all code help |

No ⌘ chord is one Ghostty or kitty binds by default, so every one reaches the console;
digits, ⌘T, ⌘W and the rest belong to the terminal.

An editor pane has language help from the host's language servers, the same in every app.
Completions open as you type; `↑` `↓` choose one, `Tab` or Enter takes the one chosen, and
with none chosen both keys do what they always do. Esc closes what is open. Most help runs
none of the folder's own code; the help that would (build scripts, plugins) asks once per
folder, and `⌥c` answers.

A chat pane is solo's chat, the same code: composer with history and paste
markers, `/` verbs, `@` files, `esc esc` for the entry tree, `/plantree`, the
permission popup (`y` / `a` / `n`), the working line and orb, the status row.
Tab accepts a ghost suffix or a completion row while one is showing, and with nothing
showing completes the token at the cursor. `ctrl+.` lists spelling guesses for the word
before the cursor; it needs the kitty keyboard protocol (Ghostty, kitty, WezTerm), since a
legacy terminal sends no ctrl+. at all. Esc closes a list and leaves the draft.
