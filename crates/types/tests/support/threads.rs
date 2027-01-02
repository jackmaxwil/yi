/// A test's own thread. Included by path, as [`std::thread::spawn`] is refused in this workspace.
#[expect(
    clippy::disallowed_methods,
    reason = "a test that gets no thread fails, which is right"
)]
pub fn spawn<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> std::thread::JoinHandle<T> {
    std::thread::spawn(work)
}
