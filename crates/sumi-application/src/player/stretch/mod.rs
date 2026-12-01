//! Time-stretch processing and bounded callback delivery.

pub mod delivery;
pub(crate) mod playback;
pub mod stream;
mod transition;
pub(crate) mod window_source;

#[cfg(test)]
mod tests;
