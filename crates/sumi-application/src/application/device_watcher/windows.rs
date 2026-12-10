use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, SyncSender},
};
use std::thread::{self, JoinHandle};

use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        Media::Audio::{
            DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
            IMMNotificationClient_Impl, MMDeviceEnumerator, eConsole, eRender,
        },
        System::Com::{
            CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
        },
    },
    core::{PCWSTR, implement},
};

enum WatchCommand {
    Changed,
    Stop,
}

#[implement(IMMNotificationClient)]
struct DeviceNotificationClient {
    commands: SyncSender<WatchCommand>,
    default_changed: Arc<AtomicBool>,
}

impl DeviceNotificationClient {
    fn notify(&self, default_changed: bool) {
        if default_changed {
            self.default_changed.store(true, Ordering::Release);
        }
        let _ = self.commands.try_send(WatchCommand::Changed);
    }
}

fn is_console_render_default_change(flow: EDataFlow, role: ERole) -> bool {
    flow == eRender && role == eConsole
}

impl IMMNotificationClient_Impl for DeviceNotificationClient_Impl {
    fn OnDeviceStateChanged(
        &self,
        _device_id: &PCWSTR,
        _new_state: DEVICE_STATE,
    ) -> windows::core::Result<()> {
        self.notify(false);
        Ok(())
    }

    fn OnDeviceAdded(&self, _device_id: &PCWSTR) -> windows::core::Result<()> {
        self.notify(false);
        Ok(())
    }

    fn OnDeviceRemoved(&self, _device_id: &PCWSTR) -> windows::core::Result<()> {
        self.notify(false);
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _default_device_id: &PCWSTR,
    ) -> windows::core::Result<()> {
        if is_console_render_default_change(flow, role) {
            self.notify(true);
        }
        Ok(())
    }

    fn OnPropertyValueChanged(
        &self,
        _device_id: &PCWSTR,
        _key: &PROPERTYKEY,
    ) -> windows::core::Result<()> {
        // Volume and other endpoint-property changes do not imply a device switch.
        Ok(())
    }
}

struct ComApartmentGuard;

impl ComApartmentGuard {
    unsafe fn initialize() -> Result<Self, String> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|error| format!("initialize the device-watcher COM apartment: {error}"))?;
        Ok(Self)
    }
}

impl Drop for ComApartmentGuard {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

pub(crate) struct DeviceWatcher {
    commands: SyncSender<WatchCommand>,
    thread: Option<JoinHandle<()>>,
}

impl DeviceWatcher {
    pub(crate) fn start(callback: Arc<dyn Fn(bool) + Send + Sync>) -> Result<Self, String> {
        let (command_tx, command_rx) = mpsc::sync_channel(1);
        let notification_tx = command_tx.clone();
        let default_changed = Arc::new(AtomicBool::new(false));
        let thread_default_changed = Arc::clone(&default_changed);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);

        let thread = thread::Builder::new()
            .name("sumi-device-watcher".into())
            .spawn(move || {
                let _com = match unsafe { ComApartmentGuard::initialize() } {
                    Ok(guard) => guard,
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                        return;
                    }
                };

                let enumerator: IMMDeviceEnumerator =
                    match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
                        Ok(enumerator) => enumerator,
                        Err(error) => {
                            let _ = ready_tx
                                .send(Err(format!("create the device enumerator: {error}")));
                            return;
                        }
                    };
                let client: IMMNotificationClient = DeviceNotificationClient {
                    commands: notification_tx,
                    default_changed: thread_default_changed,
                }
                .into();

                if let Err(error) =
                    unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }
                {
                    let _ = ready_tx.send(Err(format!("register endpoint notifications: {error}")));
                    return;
                }
                if ready_tx.send(Ok(())).is_err() {
                    let _ = unsafe { enumerator.UnregisterEndpointNotificationCallback(&client) };
                    return;
                }

                while let Ok(command) = command_rx.recv() {
                    match command {
                        WatchCommand::Changed => {
                            let default_changed = default_changed.swap(false, Ordering::AcqRel);
                            callback(default_changed);
                        }
                        WatchCommand::Stop => break,
                    }
                }

                let _ = unsafe { enumerator.UnregisterEndpointNotificationCallback(&client) };
            })
            .map_err(|error| format!("spawn the device-watcher thread: {error}"))?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                commands: command_tx,
                thread: Some(thread),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(error) => {
                let _ = thread.join();
                Err(format!(
                    "device-watcher thread exited before readiness: {error}"
                ))
            }
        }
    }
}

impl Drop for DeviceWatcher {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = self.commands.send(WatchCommand::Stop);
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{eConsole, eRender, is_console_render_default_change};
    use windows::Win32::Media::Audio::{eCapture, eMultimedia};

    #[test]
    fn only_console_render_default_events_trigger_output_switch_handling() {
        assert!(is_console_render_default_change(eRender, eConsole));
        assert!(!is_console_render_default_change(eRender, eMultimedia));
        assert!(!is_console_render_default_change(eCapture, eConsole));
    }
}
