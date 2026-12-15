---
version: 0.1539.0
raise: crate tools +1, tests +20
---
Contained cargo builds on this machine started sccache through the repository rustc wrapper, and sccache failed in the sandbox: it wrote its temporary directory under `~/.cache/yi-sccache/tmp`, which lies outside the contained writable roots, and its daemon then binds a Unix socket that the sandbox refuses. `Sandbox::scrubbed_env` now sets `RUSTC_WRAPPER=` for every contained spawn, so cargo runs rustc and clippy-driver directly instead of starting the wrapper. The sandbox keeps its writable roots, network rules, and Unix-socket refusal unchanged. Contained builds lose sccache and any configured rustc wrapper, so they compile third-party crates cold and may differ from host builds that rely on wrapper flags.
