//! Kernel objects: waiting on one, such as a process or a change notification, and named mutexes, which tell the
//! first process to take a name from the others.

use crate::error::{CallError, Named};
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::time::Duration;
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::Threading::{CreateMutexW, INFINITE, WaitForSingleObject};
use windows::core::HSTRING;

/// Waits up to `timeout` for `handle` to be signaled: whether it was. A timeout longer than Windows counts (about 49
/// days) waits for good.
///
/// # Errors
///
/// When the handle can't be waited on.
pub(crate) fn wait(handle: BorrowedHandle<'_>, timeout: Duration) -> Result<bool, CallError> {
    let milliseconds = u32::try_from(timeout.as_millis()).unwrap_or(INFINITE);
    // SAFETY: the handle is open while it is borrowed; the timeout is a number.
    let woke = unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), milliseconds) };
    match woke {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => Ok(false),
        _ => Err(CallError::last("WaitForSingleObject")),
    }
}

/// A handle to a named mutex, closed when dropped. The mutex lives while any process has a handle to it, so its name
/// tells the first process to make it from the later ones. Nothing here owns or waits on it.
#[derive(Debug)]
pub struct NamedMutex {
    /// Kept only to be closed on drop, which lets go of the mutex. None for one that this process may not open.
    _handle: Option<OwnedHandle>,
    existed: bool,
}

impl NamedMutex {
    /// Makes the mutex `name`, such as `Local\Glint` for one per logon session, or opens it when it exists already,
    /// without owning it. One that this process may not open exists all the same: a program that runs as administrator
    /// made it, and this one doesn't.
    ///
    /// # Errors
    ///
    /// When Windows refuses, as for a name that another kind of object has.
    pub fn create(name: &str) -> Result<Self, CallError> {
        let name = HSTRING::from(name);
        // SAFETY: no security attributes, and `name` outlives the call.
        let made = unsafe { CreateMutexW(None, false, &name) }.named("CreateMutexW");
        // SAFETY: no arguments. It reads the error the call above left, before any other call can change it.
        let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let handle = match made {
            Ok(handle) => handle,
            Err(error) if error.code() == ERROR_ACCESS_DENIED.to_hresult() => {
                return Ok(Self {
                    _handle: None,
                    existed: true,
                });
            }
            Err(error) => return Err(error),
        };
        // SAFETY: a handle just made, which nothing else owns or closes.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };
        Ok(Self {
            _handle: Some(handle),
            existed,
        })
    }

    /// Whether the mutex existed before [`create`](Self::create) made this handle to it.
    #[must_use]
    pub fn existed(&self) -> bool {
        self.existed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::core::w;

    #[test]
    fn the_first_handle_to_a_mutex_name_takes_it() {
        let name = format!(r"Local\GlintWinTestMutex{}", std::process::id());
        let first = NamedMutex::create(&name).expect("a mutex");
        let second = NamedMutex::create(&name).expect("the same mutex");
        assert!(!first.existed());
        assert!(second.existed());
        drop((first, second));
        let again = NamedMutex::create(&name).expect("a mutex again");
        assert!(!again.existed(), "the name is free once every handle is closed");
        assert!(NamedMutex::create(r"Local\Glint\NoSuchFolder\Mutex").is_err());
    }

    /// What a Glint that runs as administrator makes is closed to one that doesn't, which is still a later one.
    #[test]
    fn a_mutex_that_may_not_be_opened_exists() {
        let name = format!(r"Local\GlintWinTestClosedMutex{}", std::process::id());
        let mut nobody = PSECURITY_DESCRIPTOR::default();
        // SAFETY: a constant that ends in a NUL; `nobody` is a local the call writes.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("D:"), SDDL_REVISION_1, &raw mut nobody, None)
        }
        .expect("a descriptor that lets nobody in");
        let attributes = SECURITY_ATTRIBUTES {
            nLength: glint_num::size_u32::<SECURITY_ATTRIBUTES>(),
            lpSecurityDescriptor: nobody.0,
            bInheritHandle: false.into(),
        };
        // SAFETY: the attributes, their descriptor and the name outlive the call.
        let made = unsafe { CreateMutexW(Some(&raw const attributes), false, &HSTRING::from(&name)) }.expect("a mutex");
        // SAFETY: a handle just made, which nothing else owns or closes.
        let made = unsafe { OwnedHandle::from_raw_handle(made.0) };
        // SAFETY: the conversion allocated it with LocalAlloc, and nothing uses it any more.
        unsafe { LocalFree(Some(HLOCAL(nobody.0))) };
        assert!(NamedMutex::create(&name).expect("it is there").existed());
        drop(made);
        assert!(!NamedMutex::create(&name).expect("a mutex").existed());
    }
}
