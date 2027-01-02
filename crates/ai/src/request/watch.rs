use std::cell::RefCell;

type Over = Box<dyn Fn() -> bool>;

thread_local! {
    /// Invariant: a request runs whole on one thread, and a pooled socket outlives its request, so
    /// the thread and not the socket knows who still waits.
    static OVER: RefCell<Option<Over>> = const { RefCell::new(None) };
}

/// Whether nobody wants what this thread's request is waiting for any more.
pub(super) fn given_up() -> bool {
    OVER.with_borrow(|over| over.as_ref().is_some_and(|over| over()))
}

/// Runs `request` on this thread, its socket waits ended within a second of `over` turning true.
pub(super) fn watched(over: impl Fn() -> bool + 'static, request: impl FnOnce()) {
    struct Clear;
    impl Drop for Clear {
        fn drop(&mut self) {
            OVER.set(None);
        }
    }
    OVER.set(Some(Box::new(over)));
    let _clear = Clear;
    request();
}
