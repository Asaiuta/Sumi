//! Keep the monitor awake for the lifetime of a playing session.
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows::{
    Win32::{
        Foundation::HANDLE,
        System::{
            Power::{
                PowerClearRequest, PowerCreateRequest, PowerRequestDisplayRequired, PowerSetRequest,
            },
            SystemServices::POWER_REQUEST_CONTEXT_VERSION,
            Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0},
        },
    },
    core::{PWSTR, w},
};

pub(super) struct DisplayRequest(OwnedHandle);

impl DisplayRequest {
    pub(super) fn acquire() -> windows::core::Result<Self> {
        let context = REASON_CONTEXT {
            Version: POWER_REQUEST_CONTEXT_VERSION,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 {
                SimpleReasonString: PWSTR(w!("Sumi music playback").as_ptr().cast_mut()),
            },
        };
        unsafe {
            let handle = PowerCreateRequest(&context)?;
            let owned = OwnedHandle::from_raw_handle(handle.0);
            PowerSetRequest(handle, PowerRequestDisplayRequired)?;
            Ok(Self(owned))
        }
    }
}

impl Drop for DisplayRequest {
    fn drop(&mut self) {
        if let Err(error) = unsafe {
            PowerClearRequest(HANDLE(self.0.as_raw_handle()), PowerRequestDisplayRequired)
        } {
            log::warn!("Cannot clear playback display request: {error}");
        }
    }
}
