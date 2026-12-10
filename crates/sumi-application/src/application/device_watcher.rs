//! Native default-output notifications where the platform exposes them.

#[cfg(not(windows))]
mod unsupported;
#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
pub(crate) use unsupported::DeviceWatcher;
#[cfg(windows)]
pub(crate) use windows::DeviceWatcher;
