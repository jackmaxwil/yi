---
version: 0.1496.0
decisions: D887
issue: Closes #2960
raise: crate orb +85
raise: comments +3
decision: Desktop depends on `crates/orb` by path, a third Yi crate beside `crates/types` and `crates/browser`, and its chat draws the TUI's thought-orb from that engine in Rune's vector drawing | the owner asked for the orb "to Ios from TUI" and "to Desktop so share the implementation across desktop and ios"; copying the engine would be refused as duplication, and its loops, exit phases and matched morphs are the TUI's only if they are the same code | drop `yi-orb` from `desktop/Cargo.toml`, `yd-core` and `yd-panes`, with `reduce/orb.rs` and `chat/orb.rs`
ledger+: desktop app | the chat pane, Just chat and the phone's conversation carry the TUI's thought-orb pinned on the composer, above any card there, 48 points a side with its state's word beside it while a turn runs and a 22-point `Yi` mark at rest; New chat shows the mark above its greeting; it is stepped by each window's poll a frame at a time and asks for no frame while it is still (`reduce::orb::tests::a_tool_shows_its_state_and_holds_it_until_the_next`, `chat::orb::tests::the_orb_rides_on_the_card_over_the_composer_outside_the_transcript`, `chat::orb::tests::the_orb_stops_asking_for_frames_once_it_rests`, T0)
cut: crates/tui/src/app/working.rs | "bash" => OrbState::Executing, | the tool and wait tables and the order the orb reads a session in moved to `OrbState::of_turn` in crates/orb, so the TUI and Desktop read one of each
shares: #2862 one line in the phone root's poll, and one child of the chat pane's composer stack, apart from that PR's narrow view
shares: #2867 one line in the phone root's poll, one child of the chat pane's composer stack, and one bullet in desktop/docs/architecture.md, apart from that PR's iPad grid
shares: #2943 one line in the phone root's poll and one dependency line in desktop/Cargo.toml, desktop/Cargo.lock and desktop/docs/deps.md, apart from that PR's square code
shares: #2866 one clause in YI_DESIGN.md §17.5, apart from that PR's pairing code
shares: #2973 one child of the chat pane's composer stack, one poll line in the phone root and one bullet in desktop/docs/architecture.md, apart from that PR's session panels
shares: #2985 one poll line in desktop/crates/phone/src/root.rs, apart from that PR's test home
shares: #2981 one dependency line in desktop/Cargo.toml, desktop/Cargo.lock and desktop/docs/deps.md, and one clause in YI_DESIGN.md §17.5, apart from that PR's JPEG frames
shares: #2980 one clause in YI_DESIGN.md §17.5, apart from that PR's browser frames
shares: #2975 one clause in YI_DESIGN.md §17.5, apart from that PR's release
shares: #2988 one child of New chat's column in desktop/crates/panes/src/new_chat/view.rs, the resting Yi mark above its greeting, apart from that PR's start screen
shares: #2966 one child of the chat pane's and Just chat's composer stacks, the mark in New chat, one poll line in each root and one dependency line in the manifests, lock and docs, apart from that PR's plus menu
shares: #2968 one child of the chat pane's composer stack, one poll line in the phone root and one bullet in desktop/docs/architecture.md, apart from that PR's chat rows and tab bar
shares: #2971 one child of the chat pane's composer stack, apart from that PR's plan panel
---
Desktop and the phone app now draw the TUI's thought-orb, pinned to the composer as the owner asked: "Pin the yi orb to be hugging the composer". It is the first row above where you type. It rides on top of any approval card, question card or plan line there, and it stays put while the conversation scrolls. It is in the layout's flow, under the scrolling transcript, so it never covers transcript text. While a turn runs it shows the looping pose of what the agent is doing (thinking, writing, running a command, reading, waiting on the person), with the state's word beside it, and it morphs between poses only at their exit points. At rest it is a small `Yi` mark. New chat, the empty state, shows the mark above its greeting.

The engine is the TUI's own `crates/orb`, now Desktop's third path dependency. The order a session is read in (`OrbState::of_turn`), with the tables from a wait and a tool's name to the orb's state and the plan's progress, moved into it, so the TUI and Desktop fill one `Turn` with the session's own wait and todo list and read one order. Desktop fills it in `yd-core` from the thread's newest turn. Each frame is drawn as discs in a Rune live canvas, with depth carried by each dot's size, ink and alpha, the way the kitty painter carries it. Each window's poll steps the orb one frame at most. It asks for the next frame only while the orb moves, so a resting mark costs no redraws on a phone's battery. Under reduced motion it holds each state's first pose.
