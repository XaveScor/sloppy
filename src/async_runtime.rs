// One root call, one outstanding wait. Only trusted native waits can suspend
// the call chain. The driver resumes it on this same thread after the OS wait.
use std::cell::Cell;
use std::future::{poll_fn, Future};
use std::task::{Context, Poll, Waker};

type Events = Cell<Option<Box<dyn FnOnce()>>>;

// The callback owns its arguments. No borrowed address can escape into the
// event slot. The adapter gets access to byte slices only while it runs.
async fn wait_native<T: 'static>(events: &Events, wait: impl FnOnce() -> T + 'static) -> T {
    let result = Rc::new(Cell::new(None));
    let slot = result.clone();
    events.set(Some(Box::new(move || slot.set(Some(wait())))));
    poll_fn(|_| match result.take() {
        Some(value) => Poll::Ready(value),
        None => Poll::Pending,
    })
    .await
}

fn drive<T>(start: impl AsyncFnOnce(&Events) -> T) -> T {
    let events = Events::new(None);
    let mut root = std::pin::pin!(start(&events));
    // No external wakers. Every pending poll registers exactly one event.
    let mut context = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(value) = root.as_mut().poll(&mut context) {
            return value;
        }
        let wait = events.take().expect("suspension without a native wait");
        wait();
    }
}
