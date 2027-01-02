//! File Explorer's windows that other programs open ([`glint_core::explorer_windows`]), in the main Glint: what they show
//! opens in its window, as a later launch asking for it would.

use crate::platform::launch::{self, Request, Target};
use crate::platform::shell_window::in_folder;
use crate::state;
use crate::unheard::{Unheard, unheard};
use async_channel::Sender;
use glint_core::explorer_windows::{Place, Shows, listen, set_on};
use glint_model::paths::into_text;
use glint_win::window::claim_front;
use gpui_kit::App;
use std::path::PathBuf;

/// Has the windows that File Explorer opens from now on, as Settings says, now and after each change. Call in the main
/// instance, once its window is there.
pub fn serve(cx: &mut App) {
    let Some(sender) = launch::sender() else { return };
    set_on(state::settings(cx).file_explorer.shown_here);
    cx.observe_global::<state::UiState>(|cx| set_on(state::settings(cx).file_explorer.shown_here))
        .detach();
    listen(ThisWindow(sender));
}

/// Glint's main window, asked as a later launch asks it.
struct ThisWindow(Sender<Request>);

impl ThisWindow {
    /// Asks the window for `request`. False as Glint quits, which alone stops it: the channel is unbounded.
    fn ask(&self, request: Request) -> bool {
        let sent = self.0.try_send(request);
        let is_sent = sent.is_ok();
        unheard(sent, Unheard::Left);
        is_sent
    }
}

impl Shows for ThisWindow {
    fn open(&self, place: &Place) -> bool {
        let Some(target) = launch::shown_here(place) else {
            return false;
        };
        // File Explorer's window is in front, which a click in another program brought there.
        claim_front();
        launch::bring_to_front();
        self.ask(Request {
            open: vec![target],
            ..Request::default()
        })
    }

    fn select(&self, place: &Place, item: PathBuf) {
        let Some(Target { path, .. }) = launch::shown_here(place) else {
            return;
        };
        let select = Some(in_folder(&path, &into_text(item)));
        self.ask(Request {
            reveal: vec![Target { path, select }],
            ..Request::default()
        });
    }
}
