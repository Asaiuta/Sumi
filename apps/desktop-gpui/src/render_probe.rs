//! Render-count instrumentation for the invalidation-scope acceptance row.
//!
//! One relaxed atomic increment per render, counted per owning surface, so a
//! workload can show *which* subtrees actually rebuilt. Compiled away entirely
//! unless the `native-probe` measurement feature is enabled: normal builds link
//! an empty `record`, so no call site needs its own `cfg`.
//!
//! Indices are part of the probe wire format. Append new surfaces at the end and
//! never renumber an existing entry.

#[cfg_attr(not(feature = "native-probe"), allow(dead_code))]
pub const SURFACES: [&str; 14] = [
    "desktop",
    "shell",
    "header",
    "sidebar",
    "library",
    "player",
    "transport",
    "lyric",
    "slider",
    "settings",
    "recent",
    "row",
    "spectrum",
    "spectrum_read",
];

pub const DESKTOP: usize = 0;
pub const SHELL: usize = 1;
pub const HEADER: usize = 2;
pub const SIDEBAR: usize = 3;
pub const LIBRARY: usize = 4;
pub const PLAYER: usize = 5;
pub const TRANSPORT: usize = 6;
pub const LYRIC: usize = 7;
pub const SLIDER: usize = 8;
pub const SETTINGS: usize = 9;
pub const RECENT: usize = 10;
pub const ROW: usize = 11;

pub const SPECTRUM: usize = 12;
pub const SPECTRUM_READ: usize = 13;

#[cfg(feature = "native-probe")]
mod counters {
    use std::sync::atomic::AtomicU64;

    pub(super) static COUNT: [AtomicU64; super::SURFACES.len()] =
        [const { AtomicU64::new(0) }; super::SURFACES.len()];
}

#[cfg(feature = "native-probe")]
#[inline]
pub fn record(index: usize) {
    use std::sync::atomic::Ordering;
    counters::COUNT[index].fetch_add(1, Ordering::Relaxed);
}

#[cfg(not(feature = "native-probe"))]
#[inline(always)]
pub fn record(_index: usize) {}

/// Current counts in `SURFACES` order. Available only in the measurement build.
#[cfg(feature = "native-probe")]
pub fn snapshot() -> Vec<(&'static str, u64)> {
    use std::sync::atomic::Ordering;
    SURFACES
        .iter()
        .zip(counters::COUNT.iter())
        .map(|(name, count)| (*name, count.load(Ordering::Relaxed)))
        .collect()
}

/// Zero every counter. Available only in the measurement build.
#[cfg(feature = "native-probe")]
pub fn reset() {
    use std::sync::atomic::Ordering;
    for count in counters::COUNT.iter() {
        count.store(0, Ordering::Relaxed);
    }
}
