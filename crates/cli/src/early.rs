pub fn early() {
    crate::contain::early();
    crate::doctor::early();
    crate::update::early();
    crate::host::early();
    crate::plugin::early();
    crate::local::early();
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "__broker")
    {
        std::process::exit(yi_runtime::secret::broker_main());
    }
}
