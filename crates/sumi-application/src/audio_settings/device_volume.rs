use std::collections::BTreeMap;

use crate::{
    config::{EngineSettings, EngineSettingsUpdate, MAX_REMEMBERED_DEVICE_VOLUMES},
    player::AudioDeviceInfo,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct DeviceOutputTransition {
    pub changed: bool,
    pub pause_before_switch: bool,
}

pub(crate) struct DefaultOutputChangePlan {
    pub volume_update: Option<EngineSettingsUpdate>,
    pub pause_before_switch: bool,
}

pub(super) fn prepare_output_update(
    current: &EngineSettings,
    update: &mut EngineSettingsUpdate,
    devices: &[AudioDeviceInfo],
) -> DeviceOutputTransition {
    let next_device_id = update.device_id.unwrap_or(current.device_id);
    let changed =
        update.device_id.is_some() && selection_changed(current.device_id, next_device_id, devices);
    update_volume_memory(
        current,
        update,
        selected_device_key(current.device_id, devices),
        selected_device_key(next_device_id, devices),
        changed,
    );
    let pause_on_switch = update
        .pause_on_device_switch
        .unwrap_or(current.pause_on_device_switch);
    DeviceOutputTransition {
        changed,
        pause_before_switch: should_pause_before_switch(changed, pause_on_switch),
    }
}

pub(super) fn default_output_volume_patch(
    current: &EngineSettings,
    old_key: Option<&str>,
    new_key: Option<&str>,
) -> Option<EngineSettingsUpdate> {
    if current.device_id.is_some() || !current.remember_device_volume || old_key == new_key {
        return None;
    }

    let volume = new_key
        .and_then(|key| current.device_volumes.get(key).copied())
        .unwrap_or(current.volume);
    let mut update = EngineSettingsUpdate {
        volume: Some(volume),
        ..EngineSettingsUpdate::default()
    };
    update_volume_memory(current, &mut update, old_key, new_key, true);

    if update.volume == Some(current.volume)
        && update
            .device_volumes
            .as_ref()
            .is_none_or(|volumes| *volumes == current.device_volumes)
    {
        return None;
    }
    Some(update)
}

pub(super) fn plan_default_output_change(
    current: &EngineSettings,
    old_key: Option<&str>,
    new_key: Option<&str>,
) -> Option<DefaultOutputChangePlan> {
    if current.device_id.is_some() {
        return None;
    }
    Some(DefaultOutputChangePlan {
        volume_update: default_output_volume_patch(current, old_key, new_key),
        pause_before_switch: should_pause_before_switch(true, current.pause_on_device_switch),
    })
}

fn should_pause_before_switch(changed: bool, enabled: bool) -> bool {
    changed && enabled
}

fn update_volume_memory(
    current: &EngineSettings,
    update: &mut EngineSettingsUpdate,
    old_key: Option<&str>,
    new_key: Option<&str>,
    switched: bool,
) {
    let remember = update
        .remember_device_volume
        .unwrap_or(current.remember_device_volume);
    if !remember {
        return;
    }

    let explicitly_enabled =
        update.remember_device_volume == Some(true) && !current.remember_device_volume;
    let explicitly_updated_map = update.device_volumes.is_some();
    let mut volumes = update
        .device_volumes
        .take()
        .unwrap_or_else(|| current.device_volumes.clone());

    if switched {
        if let Some(old_key) = old_key {
            remember_volume(
                &mut volumes,
                old_key,
                current.volume,
                Some(old_key),
                new_key,
            );
        }
        if let Some(new_key) = new_key {
            if let Some(volume) = update.volume {
                remember_volume(&mut volumes, new_key, volume, old_key, Some(new_key));
            } else if let Some(volume) = volumes.get(new_key).copied() {
                update.volume = Some(volume);
            } else {
                remember_volume(
                    &mut volumes,
                    new_key,
                    current.volume,
                    old_key,
                    Some(new_key),
                );
            }
        }
    } else {
        if explicitly_enabled && let Some(key) = old_key {
            remember_volume(&mut volumes, key, current.volume, old_key, new_key);
        }
        if let (Some(key), Some(volume)) = (old_key, update.volume) {
            remember_volume(&mut volumes, key, volume, old_key, new_key);
        }
    }

    if explicitly_updated_map || volumes != current.device_volumes {
        update.device_volumes = Some(volumes);
    }
}

fn selected_device_key(device_id: Option<usize>, devices: &[AudioDeviceInfo]) -> Option<&str> {
    let device = match device_id {
        Some(id) => devices.iter().find(|device| device.id == id),
        None => devices.iter().find(|device| device.is_default),
    }?;
    device.stable_id.as_deref()
}

fn selection_changed(
    old_device_id: Option<usize>,
    new_device_id: Option<usize>,
    devices: &[AudioDeviceInfo],
) -> bool {
    if old_device_id == new_device_id {
        return false;
    }
    match (
        selected_device_key(old_device_id, devices),
        selected_device_key(new_device_id, devices),
    ) {
        (Some(old), Some(new)) => old != new,
        _ => true,
    }
}

fn remember_volume(
    volumes: &mut BTreeMap<String, f32>,
    key: &str,
    volume: f32,
    old_key: Option<&str>,
    new_key: Option<&str>,
) {
    volumes.insert(key.to_owned(), volume);
    while volumes.len() > MAX_REMEMBERED_DEVICE_VOLUMES {
        let evict = volumes
            .keys()
            .find(|candidate| {
                Some(candidate.as_str()) != old_key && Some(candidate.as_str()) != new_key
            })
            .cloned()
            .or_else(|| volumes.keys().next().cloned());
        let Some(evict) = evict else {
            break;
        };
        volumes.remove(&evict);
    }
}
