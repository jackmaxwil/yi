---
version: 0.1543.0
issue: Closes #3063
ledger+: desktop app | on a phone, Plugins lists and Script runs the phone's own plugins as Desktop runs its own, and Plugin kit's Build has Yi on the host write a plugin under the session's panes/ folder, which the phone copies whole into its own library when the turn ends (`start::far::tests::a_phone_lists_and_runs_its_own_plugin_as_the_mac_does`, `start::far::plugins::tests::a_plugin_yi_built_on_the_host_is_copied_whole_into_the_phones_folder`, T0)
---
Plugins, Plugin kit and Script work on a phone (the owner's dogfood run of 2026-12-14: "i
want all to be functional, not to be greyed out").

- The phone's own served list (`desktop/crates/phone/src/start.rs`) names Plugins, Plugin kit
  and Script, so the host's feeds no longer grey them: they run on the phone itself, from its
  own plugin folder.

- The phone keeps its own plugin library in `panes/` beside its settings file. It looks at that
  folder and runs its plugins with the same script engine and the same library code Desktop
  uses, so Plugins lists them and Script shows and runs one, as on the Mac.
- Plugin kit's Build asks the shown session, as Desktop's does. Yi runs on the host, so the
  phone asks it to write the plugin under `panes/` in the session's working folder, not into a
  folder on the phone. When a turn that wrote ends, the phone lists the session's `panes/` and
  copies each plugin that is new or changed into its own library with `local://` reads. A plugin
  with a file not yet saved is left until it has both. The kit says "Sent to the thread: the
  pane appears as a tab when Yi saves its files" while the turn runs, and the plugin appears in
  Plugins when it has been copied.
- A plugin that fetches from the network asks a source the phone does not run yet, so its view
  waits on its fetch. Running the Mac's installed plugins on the phone is a later change.
