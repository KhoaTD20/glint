//! File Explorer's windows that other programs open, and the taskbar's button with them, shown by Glint instead.
//!
//! A folder that is opened by its default verb comes to Glint by the registry (`verbs.rs`). A program that starts
//! `explorer.exe` itself asks the registry nothing: many chat programs and browsers show a file in its folder that way
//! (`explorer.exe /select,…`), and so do the taskbar's button and a stick that is plugged in. Only the window that File
//! Explorer then opens tells of it. So the main Glint hears each window that opens, and while folders open in Glint it
//! makes one of File Explorer's invisible as it comes, reads where it is, opens that place itself, selects what is
//! selected there and closes it.
//!
//! What Glint can't show stays File Explorer's, whose window is then seen again: Control Panel, libraries, a phone, a
//! folder that won't open. So does a window that Glint itself asks File Explorer for ([`next_stays`]), and every one
//! that was there before Glint. Nothing is loaded into File Explorer and nothing is changed in Windows.

use crate::dialogs::is_file_explorer;
use crate::{crash, named_thread, spawn_or_note, verbs};
use glint_win::com::Sta;
use glint_win::message;
use glint_win::shell_windows::ExplorerView;
pub use glint_win::shell_windows::Place;
use glint_win::window::{Hwnd, OpenedHook, each_top_level};
use std::ffi::OsString;
use std::io;
use std::ops::ControlFlow;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// The mark on a window that is invisible for Glint to read it.
const MARK: &str = "Glint.ShowsInstead";

/// How long File Explorer has to say where a new window is. One that takes longer is seen again and stays.
const TOLD_WITHIN: Duration = Duration::from_secs(4);
/// How often the window is asked while an answer is expected.
const LOOK_EVERY: Duration = Duration::from_millis(25);
/// How long something may take to be selected once the window shows items. File Explorer selects what a program named as
/// soon as it has it, which is a moment after it has others.
const SELECTED_WITHIN: Duration = Duration::from_millis(700);
/// How long a folder may take to show its first item, after which nothing is expected to be selected in it.
const FILLED_WITHIN: Duration = Duration::from_secs(4);
/// How long a window that was asked to close may take.
const CLOSED_WITHIN: Duration = Duration::from_secs(3);
/// How long a window that Glint asked File Explorer for may take to open.
const STAYS_WITHIN: Duration = Duration::from_secs(8);

/// The Glint that has the windows. Both are called on a thread of their own, and may wait.
pub trait Shows: Send + Sync {
    /// Opens the place in Glint. False when it isn't one that Glint shows, which leaves the window to File Explorer.
    fn open(&self, place: &Place) -> bool;
    /// Selects the item at this path, which is in the place that was opened just before.
    fn select(&self, place: &Place, item: PathBuf);
}

/// What is done with a window, once [`listen`] has said. Process-wide, as the thread that hears windows is.
static GLINT: OnceLock<Box<dyn Shows>> = OnceLock::new();
/// Whether the person wants it, as Settings has it.
static ON: AtomicBool = AtomicBool::new(false);
/// The windows still to come that Glint asked File Explorer for, each by when.
static STAYING: Mutex<Vec<Instant>> = Mutex::new(Vec::new());

/// From now on `glint` has the windows that File Explorer opens, while the person wants it ([`set_on`]) and folders open
/// in this copy of Glint. Those that an earlier Glint left invisible are seen again. Only the first call counts.
pub fn listen(glint: impl Shows + 'static) {
    if GLINT.set(Box::new(glint)).is_err() {
        return;
    }
    named_thread("explorer-windows", || {
        heal();
        match OpenedHook::new(opened) {
            Ok(_hook) => message::run(),
            Err(error) => crash::note(format_args!("File Explorer's windows can't be heard: {error}")),
        }
    });
}

/// What the person chose, at start and whenever it changes.
pub fn set_on(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

/// Glint is about to ask File Explorer for a window, which stays there. Call it before, once for each.
pub fn next_stays() {
    let by = Instant::now() + STAYS_WITHIN;
    STAYING.lock().unwrap_or_else(PoisonError::into_inner).push(by);
}

/// Shows `item` in a window of File Explorer, selected, also where folders open in Glint: `explorer.exe` itself doesn't
/// ask what folders open with, as Windows' own call for this does.
///
/// # Errors
///
/// When `explorer.exe` can't be started.
pub fn show_in_file_explorer(item: &Path) -> io::Result<()> {
    next_stays();
    // The quotes are around the path alone, as File Explorer reads it.
    let mut given = OsString::from("/select,\"");
    given.push(item);
    given.push("\"");
    Command::new("explorer.exe").raw_arg(given).spawn().map(drop)
}

/// Whether the window that opened `now` is one that Glint asked for, of those in `staying`. It counts for one only.
fn stays(staying: &mut Vec<Instant>, now: Instant) -> bool {
    staying.retain(|by| *by > now);
    if staying.is_empty() {
        return false;
    }
    staying.remove(0);
    true
}

/// A window opened: a thread takes it from here when it is one of File Explorer's. Called for every window that opens,
/// on the thread that hears it, so it never waits.
fn opened(window: Hwnd) {
    if !ON.load(Ordering::Relaxed) || !is_file_explorer(window) {
        return;
    }
    if stays(
        &mut STAYING.lock().unwrap_or_else(PoisonError::into_inner),
        Instant::now(),
    ) {
        return;
    }
    let Some(glint) = GLINT.get() else { return };
    spawn_or_note("explorer-window", move || {
        if verbs::folders_open_here() {
            take(window, glint.as_ref(), look);
        }
    });
}

/// What is seen in a window.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Seen {
    /// Where it is, which is said first.
    At(Place),
    /// What is selected there.
    Selected(PathBuf),
}

/// Has `glint` show what `window` does, as `look` sees it, and closes the window once it has. One that Glint doesn't show
/// is seen again.
fn take(window: Hwnd, glint: &dyn Shows, look: impl FnOnce(Hwnd) -> Receiver<Seen>) {
    let Some(hidden) = Hidden::take(window) else { return };
    if shows(glint, &look(window)) {
        hidden.close();
    }
}

/// Has `glint` show what is `seen` in a window, until nothing more is. False when it can't, or nothing is seen in time.
fn shows(glint: &dyn Shows, seen: &Receiver<Seen>) -> bool {
    let Ok(Seen::At(place)) = seen.recv_timeout(TOLD_WITHIN) else {
        return false;
    };
    if !glint.open(&place) {
        return false;
    }
    // It is open there already, so a File Explorer that stops answering now only costs the selection.
    if let Ok(Seen::Selected(item)) = seen.recv_timeout(FILLED_WITHIN + SELECTED_WITHIN) {
        glint.select(&place, item);
    }
    true
}

/// Looks at `window` on a thread of its own, which a File Explorer that hangs may keep for good, and says what it sees.
fn look(window: Hwnd) -> Receiver<Seen> {
    let (say, hear) = channel();
    spawn_or_note("explorer-view", move || {
        // Left last, after the view is let go. Without an apartment nothing is seen.
        let Ok(_apartment) = Sta::enter() else { return };
        let since = Instant::now();
        let (view, place) = loop {
            // The window comes before it has a view, and the view before it is anywhere.
            if let Ok(Some(view)) = ExplorerView::of(window)
                && let Ok(place) = view.place()
            {
                break (view, place);
            }
            if since.elapsed() > TOLD_WITHIN || !window.is_window() {
                return;
            }
            std::thread::sleep(LOOK_EVERY);
        };
        let is_folder = place.folder.is_some();
        if say.send(Seen::At(place)).is_ok()
            && is_folder
            && let Some(item) = selected(&view)
        {
            // Glint may not show the place, and then nobody listens any more.
            let _ = say.send(Seen::Selected(item));
        }
    });
    hear
}

/// What is selected in `view`, which takes a folder that just opened a moment. `None` when nothing is.
fn selected(view: &ExplorerView) -> Option<PathBuf> {
    // Until when something may still be selected: a while for the first item to come, less once one has.
    let mut until = Instant::now() + FILLED_WITHIN;
    let mut is_empty = true;
    loop {
        if let Some(item) = view.selected() {
            return Some(item);
        }
        // A count that isn't said is a window that has gone.
        if view.count().ok()? > 0 && is_empty {
            is_empty = false;
            until = Instant::now() + SELECTED_WITHIN;
        }
        if Instant::now() > until {
            return None;
        }
        std::thread::sleep(LOOK_EVERY);
    }
}

/// A window that shows nothing, until this is dropped or it is closed.
struct Hidden(Hwnd);

impl Hidden {
    /// Makes `window` invisible. `None` when Windows doesn't let this Glint do that, as with a program that runs with more
    /// rights, and when a Glint has it already.
    fn take(window: Hwnd) -> Option<Self> {
        if window.mark(MARK).is_some() {
            return None;
        }
        // Marked first: a window that is invisible and not marked would never be found again.
        window.set_mark(MARK, Some(1)).ok()?;
        let hidden = Self(window);
        window.set_faded(true).ok()?;
        Some(hidden)
    }

    /// Closes the window. One that stays open after all is seen again.
    fn close(self) {
        if self.0.close().is_err() {
            return;
        }
        let since = Instant::now();
        while self.0.is_window() && since.elapsed() < CLOSED_WITHIN {
            std::thread::sleep(LOOK_EVERY);
        }
    }
}

impl Drop for Hidden {
    fn drop(&mut self) {
        if self.0.is_window() {
            show(self.0);
        }
    }
}

/// Shows `window` again.
fn show(window: Hwnd) {
    // Both fail only for a window that has gone.
    let _ = window.set_faded(false);
    let _ = window.set_mark(MARK, None);
}

/// Shows the windows again that a Glint which ended meanwhile, as after a crash, left invisible.
fn heal() {
    let mut forgotten = Vec::new();
    each_top_level(|window| {
        if window.mark(MARK).is_some() {
            forgotten.push(window);
        }
        ControlFlow::Continue(())
    });
    forgotten.into_iter().for_each(show);
}

#[cfg(test)]
mod tests {
    use super::*;
    use glint_win::message::{AppMessage, Procedure, Window};
    use std::thread::JoinHandle;

    fn place(folder: Option<&str>) -> Place {
        Place {
            folder: folder.map(PathBuf::from),
            name: folder.map_or_else(|| "::{26EE0668-A00A-44D7-9371-BEB064C98683}".into(), OsString::from),
        }
    }

    /// A Glint that shows folders only, and keeps what was asked of it.
    #[derive(Default)]
    struct Folders(Mutex<Vec<String>>);

    impl Folders {
        fn asked(&self) -> Vec<String> {
            self.0.lock().unwrap().clone()
        }
    }

    impl Shows for Folders {
        fn open(&self, place: &Place) -> bool {
            self.0.lock().unwrap().push(format!("open {}", place.name.display()));
            place.folder.is_some()
        }

        fn select(&self, place: &Place, item: PathBuf) {
            let line = format!("select {} in {}", item.display(), place.name.display());
            self.0.lock().unwrap().push(line);
        }
    }

    /// What a window shows, all said already.
    fn seen(all: &[Seen]) -> Receiver<Seen> {
        let (say, hear) = channel();
        for one in all {
            say.send(one.clone()).unwrap();
        }
        hear
    }

    #[test]
    fn a_folder_opens_in_glint_with_what_was_selected_there() {
        let glint = Folders::default();
        let folder = place(Some(r"C:\Users\An\Tài liệu"));
        assert!(shows(&glint, &seen(&[Seen::At(folder.clone())])));
        let item = PathBuf::from(r"C:\Users\An\Tài liệu\ảnh.jpg");
        assert!(shows(&glint, &seen(&[Seen::At(folder), Seen::Selected(item)])));
        assert_eq!(
            glint.asked(),
            [
                r"open C:\Users\An\Tài liệu",
                r"open C:\Users\An\Tài liệu",
                r"select C:\Users\An\Tài liệu\ảnh.jpg in C:\Users\An\Tài liệu",
            ]
        );
    }

    #[test]
    fn a_place_glint_cannot_show_and_a_window_that_says_nothing_stay() {
        let glint = Folders::default();
        assert!(!shows(&glint, &seen(&[Seen::At(place(None))])));
        assert!(!shows(&glint, &seen(&[])));
        assert_eq!(glint.asked().len(), 1);
    }

    #[test]
    fn a_window_glint_asked_for_stays_and_the_one_after_it_does_not() {
        let now = Instant::now();
        let second = Duration::from_secs(1);
        let mut staying = vec![now + second, now + second];
        assert!(stays(&mut staying, now));
        assert!(stays(&mut staying, now));
        assert!(!stays(&mut staying, now));
        // One that never came doesn't keep another program's for good.
        let mut staying = vec![now + second];
        assert!(!stays(&mut staying, now + 2 * second));
        assert_eq!(staying.len(), 0);
    }

    struct Theirs;

    impl Procedure for Theirs {
        fn handle(_: Hwnd, _: AppMessage, _: usize, _: isize) -> Option<isize> {
            None
        }

        fn destroyed(_: Hwnd) {
            message::quit();
        }
    }

    /// A window on a thread of its own, which ends once the window is closed.
    fn their_window() -> (Hwnd, JoinHandle<()>) {
        let (say, hear) = channel();
        let thread = std::thread::spawn(move || {
            let window = Window::hidden::<Theirs>("GlintExplorerWindowsTest", "").unwrap();
            say.send(window.handle()).unwrap();
            message::run();
        });
        (hear.recv().unwrap(), thread)
    }

    #[test]
    fn the_window_closes_once_glint_shows_its_folder() {
        let glint = Folders::default();
        let (window, thread) = their_window();
        take(window, &glint, |_| seen(&[Seen::At(place(Some(r"C:\Windows")))]));
        assert!(!window.is_window());
        thread.join().unwrap();
    }

    #[test]
    fn a_window_that_stays_is_as_it_was_and_so_is_one_a_glint_left_behind() {
        let glint = Folders::default();
        let (window, thread) = their_window();
        take(window, &glint, |window| {
            assert!(window.mark(MARK).is_some(), "it is Glint's while it is looked at");
            // Nobody takes it a second time meanwhile.
            assert!(Hidden::take(window).is_none());
            seen(&[Seen::At(place(None))])
        });
        assert!(window.is_window());
        assert_eq!(window.mark(MARK), None);
        assert_eq!(glint.asked().len(), 1);

        window.set_mark(MARK, Some(1)).unwrap();
        heal();
        assert_eq!(window.mark(MARK), None);
        window.close().unwrap();
        thread.join().unwrap();
    }
}
