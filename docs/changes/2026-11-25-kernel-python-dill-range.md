---
version: 0.1137.0
decisions: D625
issue: Closes #2386
cut: crates/kernel/src/bootstrap.rs | const SYSTEM_PYTHON_CHECK: &str = "import sys, venv, ensurepip; assert sys.version_info >= (3, 11)"; | a check with no upper bound took Homebrew's 3.15, where dill cannot pickle a function and no checkpoint lands
shares: #2388 this changes the §9.1 toolchain and venv-key bullets of docs/YI_DESIGN.md near line 766; that pull request changes line 1358, lines this one leaves alone
shares: #2387 this changes the §9.1 toolchain and venv-key bullets of docs/YI_DESIGN.md near line 766; that pull request changes lines 12 and 1248, lines this one leaves alone
shares: #2378 this changes the §9.1 toolchain and venv-key bullets of docs/YI_DESIGN.md near line 766; that pull request changes the hunk at line 914, lines this one leaves alone
shares: #2377 this changes the §9.1 toolchain and venv-key bullets of docs/YI_DESIGN.md near line 766; that pull request changes the hunk at line 914, lines this one leaves alone
shares: #2375 this changes the §9.1 toolchain and venv-key bullets of docs/YI_DESIGN.md near line 766; that pull request changes the hunk at line 914, lines this one leaves alone
shares: #2372 this changes the §9.1 toolchain and venv-key bullets of docs/YI_DESIGN.md near line 766; that pull request changes the hunk at line 914, lines this one leaves alone
decision: the kernel venv is built only on a system python from 3.11 up to but not including 3.15, the first minor where `dill` cannot pickle a function; a newer `python3` falls through to `python3.13`, `python3.12`, `python3.11`, then to uv's managed 3.11, and the range is part of the dependency venv's name so moving it never reuses a venv built under the old one (amends D238's "python3 3.11+") | Homebrew's `python3` became 3.15.2, dill 0.4.1 (the newest on PyPI, classifiers to 3.14) raises `AttributeError: 'code' object has no attribute 'co_lnotab'` on any function there, and the kernel built on it never checkpointed; a dill pin cannot help since no release supports 3.15, and a build-time pickle probe would cost a second interpreter pass per candidate to learn what the version already says | raise the range's end in `SYSTEM_PYTHON_RANGE` once a dill release pickles on 3.15
raise: crate kernel +77, crate runtime +3, tests +41, comments +2
---
The kernel's environment is no longer built on a Python its `dill` cannot checkpoint on. On a
machine whose `python3` is 3.15, a fresh home used to build the kernel venv on 3.15, where
`dill` fails to pickle any function, so no checkpoint ever landed and three kernel tests timed
out on "the debounced checkpoint never caught up". The build now takes the first of `python3`,
`python3.13`, `python3.12` and `python3.11` that is 3.11 to 3.14, else uv's own 3.11. The
accepted range is part of the venv's name, so every install builds a new venv once and a venv
already built on 3.15 is left for the stale sweep instead of being reused. `yi doctor` says
"no uv or python3 3.11 to 3.14" where it said "3.11+".
