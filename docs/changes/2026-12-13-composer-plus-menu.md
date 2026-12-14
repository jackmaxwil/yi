---
version: 0.1495.0
issue: Closes #2961
cut: desktop/crates/panes/src/chat/composer.rs | .children(mode.map(|chip| chip.shrink().min_w(HIT.of(self.tokens)))) | the owner, 2026-12-13: the permission mode is a section of the plus menu, not a chip in the pane-size row
cut: none desktop/crates/app/src/shell/view/scenes.rs
cut: none desktop/crates/panes/src/chat/composer/image.rs
cut: none desktop/crates/panes/src/chat/tools.rs
cut: none desktop/crates/ui/src/menu/command_box.rs
cut: none desktop/crates/panes/src/thread_list.rs
cut: none desktop/crates/phone/src/root/tests.rs
cut: none desktop/crates/ui/src/chrome/tabs.rs
cut: none desktop/crates/core/src/address/attach.rs
shares: #2962 messages.rs: that branch drops the Thought word inside `thought`; this one only changes how its caller decides whether it is open
shares: #2920 messages.rs and pane.rs: that branch adds a child transcript's rows; this one adds a field to `Chat` and `Frame` beside them
shares: #2908 tools.rs: that branch changes a cut result's press; this one only changes whether a step is drawn open
shares: #2943 messages.rs and phone root.rs: separate lines; this one registers the pop-up hook on the phone's `App`
shares: #2928 panes/src/lib.rs arrives through the base branch of #2867, which carries its commits; this change does not edit it
shares: #2968 both carry #2867's base; of that branch's own files this one adds a scene beside its scenes, a test helper in tests/phone.rs, and the open-or-not decision in messages.rs and tools.rs, not their tool rows
shares: #2938 docs/deps.md and Cargo.lock: separate rows; this one adds yd-panes to `base64`'s users
shares: #2929 docs/deps.md: separate rows; this one adds yd-panes to `base64`'s users
shares: #2971 chat/pane.rs and pane/scenes.rs: that branch hides dropped plan steps; this one adds `Chat::view` and a composer field, and scenes.rs arrives through #2867's base
shares: #2886 phone root.rs: separate lines; this one registers the pop-up hook on the phone's `App`
---
The pane-size composer's row is now a plus button, a short model chip and send, on the phone and in
Desktop's panes alike. Before this change, an iPhone 17 Pro's 402 points cut the model chip to
`DeepSeek V4.1 Flash 1017 · mi…` and the mode chip to `y…`.

- The plus button opens one menu: Attach Image, Attach File, the thread's permission modes (the
  current one checked) and the view: Compact, Reasoning or Verbose. The mode chip is gone from the
  pane-size row; New chat and the document keep their reading-size row, which has room for it.
- Attach Image opens the photo library on iOS (`Tx::pick_photos`). The photo is kept in the app's
  folder, as a pasted image is, and its bytes go with the prompt as an ACP image block
  (`Thing::image`), so a far host that cannot open the phone's path still reads it; a pasted
  image now goes the same way. An image the server's own check (`image_defect`, the one list of
  types) would drop from the prompt goes as a link to its kept file instead, and a picked photo
  says so over the box. Where the system has no photo library, as on the Mac, it opens the
  file chooser filtered to images, and where the library fails it says so over the box and opens
  the chooser. A photo that is not attached (twelve things are attached already, its bytes could
  not be read or kept) says why over the box, `Not attached: …`, until the draft next changes.
  `Inline` sits on `Thing` beside the field that holds it.
- `base64` joins yd-panes (desktop/docs/deps.md), already in the lock through Rune and yd-sources.
- The model chip names the model without a trailing build or date number (`DeepSeek V4.1 Flash`)
  and marks its effort in a fainter ink after it, `minimal` and `medium` shortened to `min` and
  `med`. It still opens the model picker.
- The view is the terminal's transcript modes: Compact folds thoughts and steps to their line,
  which is how the pane drew them before; Reasoning opens every thought; Verbose opens every thought
  and every step's command and output. A press still folds or opens one row against the view. The
  view is the pane's own (`Chat::view`), and the chat pane draws it through one function
  (`Frame::open`), the same on every client.
- iOS has no pop-up menu of its own: Rune answers `Tx::popup_menu` there with nothing at once, so
  the model chip's picker could not open on the phone. The phone app now draws every pop-up request
  in its window (`yd_ui::menu::popup`, through `rune_kit::Menu::from_popup_menu`), opaque with a
  line at its edge and finger-tall rows; `yd_ui::menu::popup::install` sets Rune's switch and hook
  together. A headless Desktop run installs it too, so a scene's picture shows the menu a press
  opened.
- Scene `shell/narrow-composer`, 402 by 874, on the options a Yi server sends.
- What is not reached: Attach File still sends a path the server reads, so a phone paired to a far
  host attaches a file the host cannot open; #2964 is the upload route.
