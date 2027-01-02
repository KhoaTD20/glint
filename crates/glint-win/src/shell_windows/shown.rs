//! What a File Explorer window shows: its folder, or the other place it is at, and the items selected there.
//!
//! The calling thread should be in a COM apartment, and may wait for File Explorer, whose windows answer.

use crate::com::CoTaskString;
use crate::error::{CallError, Named};
use crate::shell::IdList;
use crate::window::Hwnd;
use std::ffi::OsString;
use std::path::PathBuf;
use windows::Win32::Foundation::E_POINTER;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, IServiceProvider};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{
    IFolderView, IPersistFolder2, IShellBrowser, IShellItemArray, IShellWindows, IWebBrowserApp, SID_STopLevelBrowser,
    SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_FILESYSPATH, SVGIO_ALLVIEW, SVGIO_SELECTION, ShellWindows,
};
use windows::core::Interface;

/// Where a File Explorer window is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// The folder on disk, or none for a place that isn't one, such as Control Panel, a library or a phone.
    pub folder: Option<PathBuf>,
    /// The shell's own name for the place, which it can be opened by: a path, or `::{CLSID}` for a place that has none.
    pub name: OsString,
}

/// The view of a File Explorer window, which is asked what it shows. It stays on the thread that found it.
pub struct ExplorerView(IFolderView);

// The interface pointer says nothing.
impl std::fmt::Debug for ExplorerView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExplorerView").finish_non_exhaustive()
    }
}

impl ExplorerView {
    /// The view that `window` shows. `None` while it has none, as for a moment after the window came, and for a window
    /// that isn't File Explorer's.
    ///
    /// # Errors
    ///
    /// When File Explorer doesn't give its windows, as while it starts again.
    pub fn of(window: Hwnd) -> Result<Option<Self>, CallError> {
        // SAFETY: the class id lives until the call returns, and the caller's thread is in an apartment.
        let windows: IShellWindows =
            unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_ALL) }.named("CoCreateInstance")?;
        // SAFETY: no arguments.
        let count = unsafe { windows.Count() }.named("IShellWindows::Count")?;
        Ok((0..count).find_map(|index| {
            // One that closed meanwhile leaves its number empty, which fails as a window that isn't the one looked for.
            // SAFETY: the number is in a variant that outlives the call.
            let app: IWebBrowserApp = unsafe { windows.Item(&VARIANT::from(index)) }.ok()?.cast().ok()?;
            // SAFETY: no arguments.
            let shown_in = unsafe { app.HWND() }.ok()?;
            (shown_in.0 == window.raw())
                .then(|| view(&app).ok())
                .flatten()
                .map(Self)
        }))
    }

    /// Where it is.
    ///
    /// # Errors
    ///
    /// When File Explorer doesn't say, as for a window on its way somewhere else or closed meanwhile.
    pub fn place(&self) -> Result<Place, CallError> {
        // SAFETY: no arguments but the interface asked for.
        let folder = unsafe { self.0.GetFolder::<IPersistFolder2>() }.named("IFolderView::GetFolder")?;
        // SAFETY: no arguments. The call allocates the ID list for the caller to free.
        let list = unsafe { folder.GetCurFolder() }.named("IPersistFolder2::GetCurFolder")?;
        // SAFETY: as above: null, or an ID list nothing else frees.
        let list = unsafe { IdList::from_raw(list) }
            .ok_or_else(|| windows::core::Error::from(E_POINTER))
            .named("IPersistFolder2::GetCurFolder")?;
        Ok(Place {
            folder: list.path(),
            name: list.called(SIGDN_DESKTOPABSOLUTEPARSING).named("SHGetNameFromIDList")?,
        })
    }

    /// How many items it shows so far.
    ///
    /// # Errors
    ///
    /// When File Explorer doesn't say.
    pub fn count(&self) -> Result<i32, CallError> {
        // SAFETY: a number only.
        unsafe { self.0.ItemCount(SVGIO_ALLVIEW) }.named("IFolderView::ItemCount")
    }

    /// What each way of asking says.
    #[must_use]
    pub fn said(&self) -> String {
        // SAFETY: a probe.
        unsafe {
            let chosen = match self.0.Items::<IShellItemArray>(SVGIO_SELECTION) {
                Ok(items) => match items.GetItemAt(0) {
                    Ok(item) => match item.GetDisplayName(SIGDN_FILESYSPATH) {
                        Ok(path) => format!("{:?}", CoTaskString::new(path).to_os_string()),
                        Err(error) => format!("name: {error}"),
                    },
                    Err(error) => format!("item: {error}"),
                },
                Err(error) => format!("items: {:?}", error.code()),
            };
            format!(
                "all {:?}, chosen {:?}, marked {:?}, focused {:?}, first {chosen}",
                self.0.ItemCount(SVGIO_ALLVIEW).map_err(|e| e.code()),
                self.0.ItemCount(SVGIO_SELECTION).map_err(|e| e.code()),
                self.0.GetSelectionMarkedItem().map_err(|e| e.code()),
                self.0.GetFocusedItem().map_err(|e| e.code()),
            )
        }
    }

    /// The path of the first item selected in it. `None` with nothing selected, or an item that isn't on disk.
    #[must_use]
    pub fn selected(&self) -> Option<PathBuf> {
        // SAFETY: a number only, and the interface asked for. It fails with nothing selected.
        let items = unsafe { self.0.Items::<IShellItemArray>(SVGIO_SELECTION) }.ok()?;
        // SAFETY: a number, which fails when there are fewer items.
        let item = unsafe { items.GetItemAt(0) }.ok()?;
        // SAFETY: a number only. The call allocates the string for the caller to free.
        let path = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?;
        // SAFETY: as above: a string ending in a zero that nothing else frees.
        let path = unsafe { CoTaskString::new(path) };
        Some(path.to_os_string().into())
    }
}

/// The view of the window that `app` stands for.
///
/// # Errors
///
/// When it has none, as before it has gone anywhere.
fn view(app: &IWebBrowserApp) -> windows::core::Result<IFolderView> {
    let services: IServiceProvider = app.cast()?;
    let id = SID_STopLevelBrowser;
    // SAFETY: the service's id lives until the call returns.
    let browser: IShellBrowser = unsafe { services.QueryService(&raw const id) }?;
    // SAFETY: no arguments.
    unsafe { browser.QueryActiveShellView() }?.cast()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::com::Sta;
    use crate::message::{AppMessage, Procedure, Window};

    struct Nothing;

    impl Procedure for Nothing {
        fn handle(_: Hwnd, _: AppMessage, _: usize, _: isize) -> Option<isize> {
            None
        }
    }

    #[test]
    fn a_window_that_is_not_file_explorers_has_no_view() {
        let _apartment = Sta::enter().expect("the test thread enters an apartment");
        let other = Window::hidden::<Nothing>("GlintShownTest", "").expect("a window");
        // A test may run where nobody has signed in, and then the shell has no list of windows.
        if let Ok(view) = ExplorerView::of(other.handle()) {
            assert!(view.is_none());
        }
    }

    #[test]
    fn a_place_is_called_by_its_path_or_by_its_number() {
        let _apartment = Sta::enter().expect("the test thread enters an apartment");
        let windows = PathBuf::from(std::env::var_os("SystemRoot").expect("SystemRoot is set"));
        let folder = IdList::parse(&windows).expect("Windows' folder parses");
        let named = |list: &IdList| list.called(SIGDN_DESKTOPABSOLUTEPARSING).expect("it has a name");
        let name = named(&folder);
        assert!(name.eq_ignore_ascii_case(&windows), "{name:?}");

        let this_pc = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
        let place = IdList::parse(this_pc.as_ref()).expect("This PC parses");
        assert!(named(&place).eq_ignore_ascii_case(this_pc));
        assert_eq!(place.path(), None);
    }
}
