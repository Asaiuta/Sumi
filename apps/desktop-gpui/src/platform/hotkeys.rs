//! Shortcut registration intent and effective state; Win32 ownership stays on the window thread.
use crate::{
    preferences::Preferences,
    shortcuts::{Action, Binding, Scope},
};
use gpui_kit::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Occupied,
    Invalid,
    Unavailable,
}
impl Failure {
    pub fn message(self) -> &'static str {
        match self {
            Self::Occupied => crate::tr!("platform.already_taken_by_the_os_or_another_app"),
            Self::Invalid => crate::tr!("platform.invalid_key_combination"),
            Self::Unavailable => {
                crate::tr!("platform.could_not_register_global_shortcuts_try_again")
            }
        }
    }
}
#[derive(Default)]
pub struct State {
    pub generation: u64,
    pub recording: bool,
    pub applied_generation: u64,
    pub registered: BTreeMap<Action, Binding>,
    pub conflicts: BTreeMap<Action, Failure>,
    #[cfg(windows)]
    wake: Option<std::sync::Arc<super::RefreshState>>,
}
impl Global for State {}
pub fn init(cx: &mut App) {
    if cx.try_global::<State>().is_none() {
        cx.set_global(State::default());
    }
}
pub fn invalidate(cx: &mut App) {
    cx.update_global::<State, _>(|state, _| {
        state.generation = state.generation.wrapping_add(1);
        state.registered.clear();
        state.conflicts.clear();
        #[cfg(windows)]
        if let Some(wake) = &state.wake {
            let _ = wake.refresh(super::REFRESH_HOTKEYS);
        }
    });
}
pub fn record(recording: bool, cx: &mut App) {
    if cx.global::<State>().recording != recording {
        cx.global_mut::<State>().recording = recording;
        invalidate(cx);
    }
}
pub fn owns_key(action: Action, key: &Keystroke, cx: &App) -> bool {
    let Some(state) = cx.try_global::<State>() else {
        return false;
    };
    Binding::from_key(key).is_some_and(|binding| state.registered.get(&action) == Some(&binding))
}
pub fn probe(binding: Binding, cx: &mut App) -> async_channel::Receiver<Result<(), Failure>> {
    let (reply, result) = async_channel::bounded(1);
    #[cfg(windows)]
    {
        let generation = cx.global::<State>().generation;
        let request = super::Message::ProbeShortcut {
            generation,
            binding,
            reply: reply.clone(),
        };
        let sent = cx.try_global::<super::Controller>().is_some_and(|owner| {
            owner.phase != super::Phase::Quitting && owner.sender.try_send(request).is_ok()
        });
        if !sent {
            let _ = reply.try_send(Err(Failure::Unavailable));
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (binding, cx);
        let _ = reply.try_send(Err(Failure::Unavailable));
    }
    result
}

#[cfg(windows)]
pub(super) fn connect(wake: std::sync::Arc<super::RefreshState>, cx: &mut App) -> Subscription {
    init(cx);
    cx.global_mut::<State>().wake = Some(wake);
    let preferences = cx.global::<Preferences>();
    let mut enabled = preferences.global_enabled;
    let mut bindings = preferences.global_shortcuts.clone();
    invalidate(cx);
    cx.observe_global::<Preferences>(move |cx| {
        let next = cx.global::<Preferences>();
        if next.global_enabled != enabled || next.global_shortcuts != bindings {
            enabled = next.global_enabled;
            bindings = next.global_shortcuts.clone();
            invalidate(cx);
        }
    })
}
#[cfg(windows)]
pub(super) struct Config {
    pub generation: u64,
    pub enabled: bool,
    pub bindings: BTreeMap<Action, Binding>,
}
#[cfg(windows)]
pub(super) fn config(cx: &mut App) -> Config {
    let state = cx.global::<State>();
    let preferences = cx.global::<Preferences>();
    let enabled = preferences.global_enabled && !state.recording;
    Config {
        generation: state.generation,
        enabled,
        bindings: if enabled {
            Action::ALL
                .into_iter()
                .filter_map(|action| {
                    preferences
                        .global_shortcuts
                        .get_for(action, Scope::Global)
                        .map(|binding| (action, binding))
                })
                .collect()
        } else {
            BTreeMap::new()
        },
    }
}
#[cfg(windows)]
pub(super) struct Effective {
    pub registered: BTreeMap<Action, Binding>,
    pub conflicts: BTreeMap<Action, Failure>,
}
#[cfg(windows)]
pub(super) fn publish(generation: u64, effective: Effective, cx: &mut App) {
    let Effective {
        registered,
        conflicts,
    } = effective;
    if cx.global::<State>().generation != generation {
        return;
    }
    cx.update_global::<State, _>(|state, _| {
        state.applied_generation = generation;
        state.registered = registered;
        state.conflicts = conflicts;
    });
}
#[cfg(windows)]
pub(super) mod native;
