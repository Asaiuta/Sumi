use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use tokio::{
    sync::mpsc,
    time::{Instant, MissedTickBehavior, interval_at},
};

use super::device_watcher::DeviceWatcher;
use crate::player::{AudioDeviceInfo, AudioPlayer};

const POLL_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DefaultOutputChange {
    pub previous_stable_id: Option<String>,
    pub current_stable_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DefaultOutputObservation {
    stable_id: Option<String>,
    name: Option<String>,
}

impl DefaultOutputObservation {
    fn from_devices(devices: &[AudioDeviceInfo]) -> Self {
        let default = devices.iter().find(|device| device.is_default);
        Self {
            stable_id: default.and_then(|device| device.stable_id.clone()),
            name: default.map(|device| device.name.clone()),
        }
    }

    fn identity(&self) -> Option<String> {
        self.stable_id
            .as_ref()
            .map(|id| format!("id:{id}"))
            .or_else(|| self.name.as_ref().map(|name| format!("name:{name}")))
    }
}

#[derive(Clone, Copy)]
enum MonitorWake {
    NativeDeviceEvent,
    NativeWatcherClosed,
    FallbackPoll,
}

pub(crate) fn start() -> mpsc::Receiver<DefaultOutputChange> {
    spawn_monitor(AudioPlayer::list_devices)
}

fn spawn_monitor(
    enumerate_devices: impl Fn() -> Vec<AudioDeviceInfo> + Send + Sync + 'static,
) -> mpsc::Receiver<DefaultOutputChange> {
    let (change_tx, change_rx) = mpsc::channel(1);
    let enumerate_devices = Arc::new(enumerate_devices);
    tokio::spawn(async move {
        let (device_event_tx, mut device_event_rx) = mpsc::channel(1);
        let default_device_changed = Arc::new(AtomicBool::new(false));
        let callback_changed = Arc::clone(&default_device_changed);
        let callback_tx = device_event_tx.clone();
        let callback: Arc<dyn Fn(bool) + Send + Sync> = Arc::new(move |is_default_change| {
            if is_default_change {
                callback_changed.store(true, Ordering::Release);
            }
            let _ = callback_tx.try_send(());
        });
        let watcher = match DeviceWatcher::start(callback) {
            Ok(watcher) => {
                log::info!("Native default-output device notifications are active");
                Some(watcher)
            }
            Err(error) => {
                log::warn!(
                    "Native default-output notifications unavailable; using polling: {error}"
                );
                None
            }
        };
        drop(device_event_tx);

        let mut watcher_active = watcher.is_some();
        let mut poll = interval_at(Instant::now() + POLL_INTERVAL, POLL_INTERVAL);
        poll.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut observed = None;
        let enumerate_initial = Arc::clone(&enumerate_devices);
        match tokio::task::spawn_blocking(move || enumerate_initial()).await {
            Ok(devices) => observed = Some(DefaultOutputObservation::from_devices(&devices)),
            Err(error) => log::warn!("Could not enumerate initial output devices: {error}"),
        }

        loop {
            let wake = tokio::select! {
                _ = change_tx.closed() => break,
                event = device_event_rx.recv(), if watcher_active => {
                    if event.is_some() {
                        MonitorWake::NativeDeviceEvent
                    } else {
                        MonitorWake::NativeWatcherClosed
                    }
                }
                _ = poll.tick(), if !watcher_active => MonitorWake::FallbackPoll,
            };
            if matches!(wake, MonitorWake::NativeWatcherClosed) {
                watcher_active = false;
                log::warn!("Native default-output watcher stopped; using polling");
                continue;
            }
            let native_default_change = match wake {
                MonitorWake::NativeDeviceEvent => {
                    default_device_changed.swap(false, Ordering::AcqRel)
                }
                MonitorWake::FallbackPoll => false,
                MonitorWake::NativeWatcherClosed => unreachable!(),
            };
            if !native_default_change && !matches!(wake, MonitorWake::FallbackPoll) {
                continue;
            }

            let enumerate = Arc::clone(&enumerate_devices);
            match tokio::task::spawn_blocking(move || enumerate()).await {
                Ok(devices) => {
                    let current = DefaultOutputObservation::from_devices(&devices);
                    if let Some(change) =
                        output_change(&mut observed, current, native_default_change)
                        && change_tx.send(change).await.is_err()
                    {
                        break;
                    }
                }
                Err(error) => log::warn!("Could not enumerate output devices: {error}"),
            }
        }
        drop(watcher);
    });
    change_rx
}

fn output_change(
    observed: &mut Option<DefaultOutputObservation>,
    current: DefaultOutputObservation,
    native_default_change: bool,
) -> Option<DefaultOutputChange> {
    let previous = observed.replace(current.clone());
    if current.name.is_none() {
        return None;
    }
    let changed = match previous.as_ref() {
        Some(previous) => previous.identity() != current.identity(),
        None => native_default_change,
    };
    changed.then(|| DefaultOutputChange {
        previous_stable_id: previous.and_then(|previous| previous.stable_id),
        current_stable_id: current.stable_id,
    })
}

#[cfg(test)]
mod tests {
    use super::{DefaultOutputObservation, output_change};
    use crate::player::AudioDeviceInfo;

    fn device(name: &str, stable_id: Option<&str>, is_default: bool) -> AudioDeviceInfo {
        AudioDeviceInfo {
            id: if is_default { 0 } else { 1 },
            name: name.into(),
            stable_id: stable_id.map(str::to_owned),
            is_default,
            sample_rate: Some(48_000),
        }
    }

    #[test]
    fn observation_uses_stable_id_or_name_to_detect_default_changes() {
        let first = DefaultOutputObservation::from_devices(&[
            device("Speakers", Some("endpoint-a"), true),
            device("Headphones", Some("endpoint-b"), false),
        ]);
        let second = DefaultOutputObservation::from_devices(&[device("Speakers", None, true)]);
        let third = DefaultOutputObservation::from_devices(&[device("USB DAC", None, true)]);
        assert_eq!(first.identity().as_deref(), Some("id:endpoint-a"));
        assert_eq!(second.identity().as_deref(), Some("name:Speakers"));
        assert_ne!(second.identity(), third.identity());
    }

    #[test]
    fn ambiguous_same_name_is_not_treated_as_a_different_identity() {
        let mut observed = Some(DefaultOutputObservation::from_devices(&[
            device("Speakers", None, true),
            device("Speakers", None, false),
        ]));
        let changed = output_change(
            &mut observed,
            DefaultOutputObservation::from_devices(&[
                device("Speakers", None, false),
                device("Speakers", None, true),
            ]),
            true,
        );
        assert!(changed.is_none());
    }

    #[test]
    fn native_change_without_a_baseline_emits_an_unidentified_previous_endpoint() {
        let mut observed = None;
        let change = output_change(
            &mut observed,
            DefaultOutputObservation::from_devices(&[device("Speakers", Some("a"), true)]),
            true,
        )
        .unwrap();
        assert_eq!(change.previous_stable_id, None);
        assert_eq!(change.current_stable_id.as_deref(), Some("a"));
    }
}
