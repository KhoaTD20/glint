//! Settings → Windows: one switch that has Glint wherever Windows would show File Explorer, and the switches it stands for:
//! "Open in Glint" on File Explorer's right-click menu, opening folders here when they are double-clicked, showing what
//! other programs open in File Explorer here, and Win+E. Core does the registry work (verbs.rs) and hears File Explorer's
//! windows (`explorer_windows.rs`). An installed Glint asks once, after its first start, whether to turn the one switch on
//! ([`offer`]).

use super::SettingsView;
use super::backend::Backend;
use super::widgets::{self, bad};
use crate::dialogs::{self, Choice, Question};
use crate::kit::prelude::*;
use crate::{state, t, theme};
use glint_core::verbs::Integration;
use glint_core::win_e::needs_glint_running;
use glint_model::store::Settings;
use std::sync::Arc;

/// The four switches, divided like rows of the card they sit in.
pub struct FileExplorerRows {
    backend: Arc<dyn Backend>,
    state: Option<Integration>,
    working: bool,
}

impl FileExplorerRows {
    /// Reads how File Explorer is set up.
    pub fn new(backend: Arc<dyn Backend>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let asked = backend.explorer_integration();
        cx.spawn_in(window, async move |this, cx| {
            let answer = asked.await;
            this.update(cx, |this, cx| {
                if let Ok(state) = answer {
                    this.state = Some(state);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        Self {
            backend,
            state: None,
            working: false,
        }
    }

    /// (available, menu, by default, Win+E), as last read.
    #[must_use]
    pub fn flags(&self) -> (bool, bool, bool, bool) {
        self.state.as_ref().map_or((false, false, false, false), |s| {
            (s.available, s.on.menu, s.on.by_default, s.on.win_e)
        })
    }

    /// Changes together the three that are in the registry (`change`).
    pub fn change(&mut self, menu: bool, by_default: bool, win_e: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.working = true;
        cx.notify();
        let asked = self.backend.set_explorer_integration(menu, by_default, Some(win_e));
        cx.spawn_in(window, async move |this, cx| {
            let answer = asked.await;
            this.update_in(cx, |this, window, cx| {
                this.working = false;
                match answer {
                    Ok(state) => this.state = Some(state),
                    Err(error) => bad(
                        window,
                        cx,
                        t!("Couldn't change File Explorer's settings"),
                        error.to_string(),
                    ),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl FileExplorerRows {
    /// Why this copy of Glint can't change File Explorer's settings.
    fn unavailable(&self) -> SharedString {
        if self.state.as_ref().is_some_and(|s| s.store) {
            t!(
                "Windows doesn't let apps from the Microsoft Store change File Explorer's settings. Glint's setup program, from glint.rafd.tech, can"
            )
        } else {
            needs_installing()
        }
    }
}

impl FileExplorerRows {
    /// The switch for the windows that File Explorer opens. It is Glint's own setting, which counts while folders open here.
    fn windows_row(
        on: bool,
        disabled: bool,
        hint: impl Fn(SharedString) -> Option<SharedString>,
        t: &theme::Tokens,
        cx: &Context<Self>,
    ) -> AnyElement {
        widgets::switch_row(
            "file-explorer-windows",
            t!("Show File Explorer's windows in Glint"),
            hint(with_line(
                &t!(
                    "Some programs start File Explorer themselves to show you a file. While Glint is running, the folder opens here instead, with the file selected. Control Panel, libraries and phones stay in File Explorer."
                ),
                // For translators: “Open folders in Glint by default” is the switch above this one.
                &t!("It needs “Open folders in Glint by default”."),
            )),
            on,
            disabled,
            widgets::toggler(cx, |_, on, _, cx| {
                state::update(cx, |s| s.file_explorer.shown_here = on);
                cx.notify();
            }),
            t,
        )
    }
}

/// Why a switch that needs an installed Glint is greyed out.
pub(super) fn needs_installing() -> SharedString {
    t!("Needs Glint installed with its setup program or Scoop")
}

/// `hint` with `more` on a line of its own. It is there whether the switch is on or off: a row that grew as its switch is
/// pressed would move the switch away from under the pointer.
fn with_line(hint: &SharedString, more: &SharedString) -> SharedString {
    format!("{hint}\n{more}").into()
}

/// The key the question of [`offer`] is remembered by ([`first_notice`](crate::persistence::first_notice)).
const OFFERED: &str = "offer-main-explorer";

/// Asks, once ever, whether Glint is to take File Explorer's place, where this copy is one that can and hasn't yet. The
/// switch in Settings does the same at any time, and gives the place back.
pub fn offer(window: &mut Window, cx: &mut App) {
    if cx.has_global::<crate::core_bridge::Core>() {
        offer_with(super::app_backend(cx), window, cx);
    }
}

/// [`offer`], with `backend` for core.
pub(super) fn offer_with(backend: Arc<dyn Backend>, window: &mut Window, cx: &mut App) {
    let asked = backend.explorer_integration();
    window
        .spawn(cx, async move |cx| {
            let Ok(now) = asked.await else { return };
            if !now.available || (now.on.by_default && now.on.win_e) {
                return;
            }
            cx.update(|window, cx| {
                if crate::persistence::first_notice(cx, OFFERED, "1") {
                    ask_to_take_over(backend, window, cx);
                }
            })
            .ok();
        })
        .detach();
}

/// The question itself. Closed in any way but its main button, nothing changes.
fn ask_to_take_over(backend: Arc<dyn Backend>, window: &mut Window, cx: &mut App) {
    let message = t!(
        "Folders, drives, This PC, the Recycle Bin and Win+E will open in Glint, also when another program opens File Explorer for them. Other programs' Open and Save dialogs will show Glint, and Glint will start with Windows and wait in the tray. To go back to File Explorer at any time, turn off “Use Glint as the main file explorer” in Settings, under Windows. Uninstalling Glint gives everything back too."
    );
    dialogs::choose(
        window,
        cx,
        t!("Use Glint instead of File Explorer?"),
        message,
        vec![Choice::leave("keep-file-explorer", t!("Keep File Explorer"))],
        Choice::new("use-glint", t!("Use Glint"), move |window, cx| {
            take_over_from(&backend, window, cx);
        }),
        Question::Plain,
    );
}

/// Turns on what the one switch stands for, and says how it went.
fn take_over_from(backend: &Arc<dyn Backend>, window: &mut Window, cx: &mut App) {
    let asked = backend.set_explorer_integration(true, true, Some(true));
    window
        .spawn(cx, async move |cx| {
            let answer = asked.await;
            cx.update(|window, cx| match answer {
                Ok(_) => {
                    state::update(cx, |s| set_beside(s, true));
                    let how_back = t!(
                        "To go back to File Explorer, turn off “Use Glint as the main file explorer” in Settings, under Windows."
                    );
                    let done = Notification::success(how_back).title(t!("Glint is now the main file explorer"));
                    window.push_notification(done, cx);
                }
                Err(error) => bad(
                    window,
                    cx,
                    t!("Couldn't change File Explorer's settings"),
                    error.to_string(),
                ),
            })
            .ok();
        })
        .detach();
}

/// The settings of Glint's own that the one switch stands for. Turned off, Glint stays in the tray as it was.
pub(super) fn set_beside(settings: &mut Settings, on: bool) {
    settings.file_dialogs.on = on;
    if on {
        settings.file_explorer.shown_here = true;
        settings.startup.keep_in_tray = true;
        settings.startup.start_with_windows = true;
    }
}

impl SettingsView {
    /// Whether Glint is wherever Windows and other programs would show File Explorer, and there from sign-in on, as the
    /// one switch leaves it.
    pub(super) fn is_main_explorer(&self, s: &Settings, cx: &App) -> bool {
        let (available, _, by_default, win_e) = self.integration.read(cx).flags();
        let there = s.startup.keep_in_tray && s.startup.start_with_windows;
        available && by_default && win_e && s.file_explorer.shown_here && s.file_dialogs.on && there
    }

    /// The one switch.
    pub(super) fn main_explorer(&self, s: &Settings, t: &theme::Tokens, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.integration.read(cx);
        let available = rows.flags().0;
        let hint = if available {
            with_line(
                &t!(
                    "Folders, drives, This PC, the Recycle Bin and Win+E open here, also when another program opens File Explorer for them. Other programs' Open and Save dialogs show Glint, and Glint waits in the tray from when you sign in."
                ),
                // For translators: “Quick search” is the page of Settings with the switches “Keep running in the tray” and
                // “Start with Windows”, which stay on.
                &t!(
                    "Turning it off leaves Glint in the tray and starting with Windows: Quick search has the switches for that."
                ),
            )
        } else {
            rows.unavailable()
        };
        let disabled = !available || rows.working;
        let row = widgets::switch_row(
            "main-explorer",
            t!("Use Glint as the main file explorer"),
            Some(hint),
            self.is_main_explorer(s, cx),
            disabled,
            widgets::toggler(cx, Self::take_over),
            t,
        );
        widgets::section("main-explorer", t!("In place of File Explorer"), None, vec![row], t)
    }

    /// Everything the switch stands for, on or off. Turned off, Glint stays in the tray as it was, and on File Explorer's
    /// menu if it is there.
    fn take_over(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.integration.update(cx, |rows, cx| {
            let menu = rows.flags().1;
            rows.change(on || menu, on, on, window, cx);
        });
        state::update(cx, |s| set_beside(s, on));
    }
}

impl Render for FileExplorerRows {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(cx).clone();
        let (available, menu, by_default, win_e) = self.flags();
        let disabled = !available || self.working;
        let win_e_hint = if needs_glint_running() {
            t!(
                "While Glint is running, Win+E opens This PC here instead of File Explorer. To have it at any time, turn on Keep running in the tray and Start with Windows."
            )
        } else {
            t!(
                "Win+E opens This PC here instead of File Explorer. Turning it off, or uninstalling Glint, gives Win+E back to File Explorer."
            )
        };
        // Why they can't be changed is said once, by the switch for all of them.
        let hint = |text: SharedString| available.then_some(text);
        let rows = vec![
            widgets::switch_row(
                "file-explorer-menu",
                t!("Open in Glint from File Explorer"),
                hint(with_line(
                    &t!(
                        "On the right-click menu of folders, drives and empty space in a folder (Show more options on Windows 11)"
                    ),
                    // For translators: under “Open in Glint from File Explorer”, about the switches “Open folders in Glint
                    // by default”, “Show File Explorer's windows in Glint” and “Win+E opens Glint” below it.
                    &t!("The ones below need it, and go off with it."),
                )),
                menu,
                disabled,
                widgets::toggler(cx, move |this, on, window, cx| {
                    this.change(on, on && by_default, on && win_e, window, cx);
                }),
                &t,
            ),
            widgets::switch_row(
                "file-explorer-default",
                t!("Open folders in Glint by default"),
                hint(t!(
                    "Double-clicking a folder or a drive in File Explorer, or a folder, This PC or the Recycle Bin on the desktop, opens it here. Libraries, Control Panel and phones stay in File Explorer."
                )),
                by_default,
                disabled,
                widgets::toggler(cx, move |this, on, window, cx| {
                    this.change(menu || on, on, win_e, window, cx);
                }),
                &t,
            ),
            Self::windows_row(
                by_default && state::settings(cx).file_explorer.shown_here,
                disabled || !by_default,
                hint,
                &t,
                cx,
            ),
            widgets::switch_row(
                "file-explorer-win-e",
                t!("Win+E opens Glint"),
                hint(win_e_hint),
                win_e,
                disabled,
                widgets::toggler(cx, move |this, on, window, cx| {
                    this.change(menu || on, by_default, on, window, cx);
                }),
                &t,
            ),
        ];
        col().children(widgets::divided(rows, &t))
    }
}
