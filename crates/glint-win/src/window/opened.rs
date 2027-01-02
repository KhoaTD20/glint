//! Hearing of each window that a program opens, as the taskbar does.

use super::Hwnd;
use crate::error::CallError;
use crate::message::{AppMessage, Procedure, Window};
use std::cell::Cell;
use windows::Win32::UI::WindowsAndMessaging::{
    DeregisterShellHookWindow, HSHELL_WINDOWCREATED, RegisterShellHookWindow,
};

/// The window that Windows tells.
const CLASS: &str = "GlintOpenedListener";

/// Hears of each window that opens with a button on the taskbar while it lives, in front or behind: Windows calls the
/// function it was made with for each one, on the thread that made it, while that thread waits for its messages. It stays
/// on that thread: it isn't `Send`.
#[derive(Debug)]
pub struct OpenedHook(Window);

/// What the window of a hook goes by.
#[derive(Clone, Copy)]
struct Told {
    /// The message that Windows tells it with.
    message: AppMessage,
    /// What is called then.
    opened: fn(Hwnd),
}

thread_local! {
    /// This thread's hook, while it has one.
    static TOLD: Cell<Option<Told>> = const { Cell::new(None) };
}

impl OpenedHook {
    /// Calls `opened` with each window that opens, until this is dropped. One to a thread.
    ///
    /// # Errors
    ///
    /// When Windows won't make the window it tells, or tell it.
    pub fn new(opened: fn(Hwnd)) -> Result<Self, CallError> {
        let message = AppMessage::registered("SHELLHOOK")?;
        let window = Window::hidden::<Listener>(CLASS, "")?;
        TOLD.set(Some(Told { message, opened }));
        // SAFETY: a window this thread just made, which takes the message as numbers.
        if !unsafe { RegisterShellHookWindow(window.handle().get()) }.as_bool() {
            TOLD.set(None);
            return Err(CallError::last("RegisterShellHookWindow"));
        }
        Ok(Self(window))
    }
}

impl Drop for OpenedHook {
    fn drop(&mut self) {
        // SAFETY: the window registered as this was made, which is destroyed after this.
        let _ = unsafe { DeregisterShellHookWindow(self.0.handle().get()) };
        TOLD.set(None);
    }
}

struct Listener;

impl Procedure for Listener {
    fn handle(_: Hwnd, message: AppMessage, what: usize, window: isize) -> Option<isize> {
        let told = TOLD.get()?;
        if message != told.message || u32::try_from(what) != Ok(HSHELL_WINDOWCREATED) {
            return None;
        }
        (told.opened)(Hwnd::from_raw(window));
        Some(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        /// The windows this thread's test hook heard of.
        static OPENED: RefCell<Vec<Hwnd>> = const { RefCell::new(Vec::new()) };
    }

    #[test]
    fn a_hook_calls_its_function_with_each_window_that_opens_and_nothing_else() {
        let hook = OpenedHook::new(|window| OPENED.with(|heard| heard.borrow_mut().push(window))).expect("a hook");
        let message = AppMessage::registered("SHELLHOOK").expect("the message");
        // Windows tells the closing of one (2) and its coming to the front (4) by the same message.
        for (what, window) in [(1, 0x1234), (2, 0x1234), (4, 0x5678), (1, 0x9ABC)] {
            let _ = hook.0.send(message, what, window);
        }
        let heard = OPENED.with(RefCell::take);
        // Another program may open a window meanwhile.
        assert!(heard.contains(&Hwnd::from_raw(0x1234)));
        assert!(heard.contains(&Hwnd::from_raw(0x9ABC)));
        assert!(!heard.contains(&Hwnd::from_raw(0x5678)));
        drop(hook);
        assert!(
            OpenedHook::new(|_| {}).is_ok(),
            "the next one is heard on the same thread"
        );
    }
}
