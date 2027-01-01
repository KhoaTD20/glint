//! Linking OneDrive ([`Sidebar::link_one_drive`]): its folder is brought to the sidebar and opened, or whoever hasn't
//! signed in yet is taken to where they do.
//!
//! Glint has no account of its own with Microsoft, nor with Google: the cloud's own program signs in, keeps the files and
//! the password, and Glint shows the folder it makes on this PC.

use super::{Sidebar, hidden};
use crate::explorer::NavOptions;
use crate::kit::prelude::*;
use crate::{core_bridge, state, t};
use glint_core::fsx::{ONE_DRIVES_SIGN_IN, OneDrive};
use glint_model::location::Location;
use glint_model::sidebar::{SidebarPart, SidebarSection};

/// Microsoft's page that OneDrive's program is downloaded from.
const ONE_DRIVES_PAGE: &str = "https://www.microsoft.com/microsoft-365/onedrive/download";

/// The notification about linking, keyed so that a newer one replaces it.
struct OneDriveToast;

impl Sidebar {
    /// Puts OneDrive's folder in the sidebar and opens it. Where nobody has signed in with its program, that program asks
    /// for the account, and the folder comes once this window is gone back to. Where the program is missing, a notice has
    /// the way to it. From Settings → Files, the sidebar's own menu and the palette.
    pub fn link_one_drive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let looking = (self.sources.one_drive)();
        cx.spawn_in(window, async move |this, cx| {
            let found = core_bridge::call(looking).await;
            this.update_in(cx, |this, window, cx| match found {
                Ok(found) => this.link(found, window, cx),
                Err(error) => window.push_notification(
                    Notification::error(error.to_string())
                        .title(t!("Couldn't look for OneDrive"))
                        .id::<OneDriveToast>(),
                    cx,
                ),
            })
            .ok();
        })
        .detach();
    }

    fn link(&mut self, found: OneDrive, window: &mut Window, cx: &mut Context<Self>) {
        // Whoever asks for it wants to see it, also where the clouds were switched off or hidden.
        if !state::settings(cx).clouds.in_sidebar {
            state::update(cx, |settings| settings.clouds.in_sidebar = true);
        }
        hidden::show_section(SidebarSection::ThisPc, cx);
        match found {
            OneDrive::Linked(accounts) => {
                let places: Vec<Location> = accounts.iter().map(|account| Location::from_path(&account.path)).collect();
                for place in &places {
                    // The sidebar names what is hidden by its text.
                    hidden::show(&SidebarPart::Drive(place.text().into_owned()), cx);
                }
                self.read_clouds(cx);
                if let Some(place) = places.into_iter().next() {
                    self.explorer
                        .update(cx, |explorer, cx| explorer.navigate(place, NavOptions::default(), cx));
                }
            }
            OneDrive::SignedOut => {
                cx.open_url(ONE_DRIVES_SIGN_IN);
                window.push_notification(
                    Notification::info(t!(
                        "Sign in to your Microsoft account in the window that OneDrive opens. Its folder then comes to the sidebar, under This PC."
                    ))
                    .title(t!("Linking OneDrive"))
                    .id::<OneDriveToast>(),
                    cx,
                );
            }
            OneDrive::Missing => window.push_notification(
                Notification::info(t!(
                    "Install Microsoft's OneDrive and sign in to it. Its folder then comes to the sidebar, under This PC."
                ))
                .title(t!("OneDrive isn't on this PC"))
                .id::<OneDriveToast>()
                .action(|_, _, _| {
                    Button::new("get-onedrive")
                        .label(t!("Get OneDrive"))
                        .on_click(|_, _, cx| cx.open_url(ONE_DRIVES_PAGE))
                }),
                cx,
            ),
        }
    }
}
