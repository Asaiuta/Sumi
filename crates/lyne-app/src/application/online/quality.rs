/// Quality tiers from highest to lowest. Used as the fallback ladder when a
/// requested tier returns no playable URL or only a trial preview.
const QUALITY_LADDER: [&str; 8] = [
    "jymaster", "sky", "jyeffect", "hires", "lossless", "exhigh", "higher", "standard",
];

/// Returns the fallback ladder starting at `requested` (inclusive) and
/// descending to the lowest tier. Unknown tiers fall back to the full ladder so
/// playback still has a chance to succeed.
pub(crate) fn quality_fallback_ladder(requested: &str) -> Vec<&'static str> {
    match QUALITY_LADDER
        .iter()
        .position(|tier| tier.eq_ignore_ascii_case(requested))
    {
        Some(idx) => QUALITY_LADDER[idx..].to_vec(),
        None => QUALITY_LADDER.to_vec(),
    }
}

/// Rank of a quality tier in the ladder (0 = best). Lower rank means higher
/// quality. `None` for tiers outside the ladder. Used to compare cached tiers
/// against a requested tier ("at or above requested" == rank <= requested rank).
pub(crate) fn quality_rank(level: &str) -> Option<usize> {
    QUALITY_LADDER
        .iter()
        .position(|tier| tier.eq_ignore_ascii_case(level))
}
