//! Streaming playback windowed primitives.
//!
//! The player callback, persistent producer, and audio runtime consume these
//! modules in production (`player/mod.rs`, `player/playback_config.rs`,
//! `player/audio_thread.rs`, `player/command_handlers.rs`, `player/state.rs`).

pub(crate) mod callback_window;
pub(crate) mod memory;
pub(crate) mod pcm_window;
pub(crate) mod producer;
pub(crate) mod rt_view;
pub(crate) mod session;
pub(crate) mod source;
