---
issue: Refs #1719
raise: crate acp +5, crate cli +2, crate permission +247, crate runtime +81, tests +810, comments +27
growth: +335 the fourth mode, the limits it keeps, and the home check that stands in for the sandbox it drops; weighed reusing the `rm` denylist alone (it misses `find ~ -delete`, `"$HOME"/*` and a bare `cd`), a check for commands that walk above a key store (cut: it refused ordinary work in home and still missed a piped `find`) and adding the mode to the config file and setup menu (cut, since an agent can write that file)
cut: none crates/permission/src/decide.rs
cut: none crates/permission/src/lib.rs
cut: none crates/runtime/src/permission.rs
shares: #3136 this branch replaces it; that one closes unmerged
shares: #3141 it carries an earlier copy of the noclip mode; whichever lands second keeps this branch's version of the mode
shares: #2823 both add rows to the generated flag lists and the CLI reference; whichever lands second keeps both
shares: #3169 separate edits in crates/cli/src/shells.rs; the two branches merge without a conflict
shares: #3165 separate edits in docs/YI_DESIGN.md; the two branches merge without a conflict
shares: #3161 separate edits in crates/cli/src/shells.rs; the two branches merge without a conflict
shares: #3158 separate edits in docs/YI_DESIGN.md; the two branches merge without a conflict
shares: #3157 separate edits in crates/runtime/src/tools.rs; the two branches merge without a conflict
shares: #3139 separate edits in crates/cli/tests/remote_attach.rs; the two branches merge without a conflict
shares: #3137 separate edits in crates/cli/src/shells.rs and docs/YI_DESIGN.md; the two branches merge without a conflict
shares: #3135 separate edits in crates/acp/src/daemon.rs; the two branches merge without a conflict
shares: #3132 separate edits in the acp daemon, args.rs and kernel.rs; the two branches merge without a conflict
shares: #3122 separate edits in docs/YI_DESIGN.md; the two branches merge without a conflict
decision: `PermissionMode::NoClip` is a fourth mode that runs commands outside the sandbox with the network open and asks no one, keeps what auto denies outright (the catastrophic list, a named credential store, gate rules, configured denies, the armed-command gate), and refuses the common ways to delete or move the home folder, a folder above it or a folder in it kept whole; a session or child given a wall, a write scope or a container keeps it, and neither a config file nor a daemon's flags select the mode | this change proposes a run that never stops to ask but still catches a mistaken delete of home; yolo keeps no such guard, so this is its own mode | drop the variant and the `--noclip` flag; nothing stored needs migrating
---

`yi --noclip`, or `/permissions noclip` in a running session, runs commands without a question and
without a sandbox, with the network open. It is a guard against mistakes, not a security boundary.

It refuses the common ways to delete or move the home folder, a folder above it, or one in it kept
whole (`Documents`, `Desktop`, `.config`, `.local`, `.claude`, `.yi`): `rm -rf ~`, `"$HOME"/*`,
`/Users/$USER`, `~/D*`, `~/{Documents,Desktop}`, `rm -rf /`, `find ~ -delete`, `cd; rm -rf *`,
`mv ~ /tmp/x`, `npx rimraf ~`, and `shutil.rmtree` in a cell. A child session, a cell and a command
armed to run later get the same answers; a child's relative paths are read from its own folder.

It also keeps what auto denies outright: a command or file tool that names a credential store, the
workspace `.git`, a system folder, and anything a configured deny or gate rule names. What auto would
only contain, noclip runs: `grep -r KEY ~`, `cat ~/.s*/id_rsa` and `cd ~/.ssh; cat id_rsa` read keys.
A determined command can still read them, so do not give this mode to work you do not trust.

The home check reads the command's text, so these, among others, still delete home: a script file; a
path built while a program runs, or by a function, a loop or `os.chdir` in a cell; `git clean -xfd` in
the home folder; `rsync --delete` into it; a listing piped to a delete once in home (`cd; ls | xargs rm
-rf`); a one-line program that finds home another way (`Dir.home` in Ruby, `pwd.getpwuid` in Python).

It also refuses some harmless commands. It cannot tell a quoted mention from a use, so `git commit -m
"Refuse rm -rf ~"` is refused, and so is `find ~ -name .DS_Store -delete`. A delete in the same command
as any mention of home, its parent or a kept folder is refused too, much as auto does: `cp build.zip
~/Desktop && rm build.zip`. Run the two separately.

A limit given to a session holds. With `--deny-read`, `--deny-write`, `--deny-url` or `--scope`, commands
stay in the sandbox that enforces it. `--isolation container` keeps shell commands in the container,
and the write and edit tools, which run on this machine, refuse a path outside the session's folder.
Python in a cell and your own tool programs still run on this machine, in the kernel's sandbox. Switching a parent to
noclip lifts no wall, scope or container from a running child, and switching back restores nothing.

Each session you open in a `yi --noclip` run gets the mode, one already going too. It keeps the mode
after you quit, until you change it or Yi's server unloads it (about ten idle minutes, sooner when
memory is short, or a restart), and then comes back in your configured mode. Sessions opened by a later
plain `yi` do not get it: `permissions.mode` does not accept it, a server that `yi --noclip` starts does
not hold it as a default, and `yi serve --noclip` is refused: an agent whose workspace is the home
folder can write those files. An advisor's hold arrives as a warning, since the mode asks no one.
