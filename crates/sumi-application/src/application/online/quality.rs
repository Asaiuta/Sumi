//! NetEase playback protocol strings use the shared provider quality ladder.
use crate::stream_quality::NcmQuality;
use futures_util::{Stream, StreamExt};

/// Selects the highest available tier in a concurrently resolved batch.
/// Lower-tier requests are dropped as soon as the preferred tier succeeds.
pub(crate) async fn select_quality_batch<T, E, S>(
    mut requests: S,
    batch_len: usize,
) -> Result<Option<T>, E>
where
    S: Stream<Item = (usize, Result<Option<T>, E>)> + Unpin,
{
    let mut lower_result = None;
    while let Some((index, result)) = requests.next().await {
        if index != 0 {
            lower_result = Some(result);
            continue;
        }

        let higher_result = result?;
        if higher_result.is_some() || batch_len == 1 {
            return Ok(higher_result);
        }

        return match lower_result {
            Some(result) => result,
            None => match requests.next().await {
                Some((_, result)) => result,
                None => Ok(None),
            },
        };
    }
    Ok(None)
}

/// Returns the fallback ladder starting at `requested` (inclusive) and
/// descending to the lowest tier. Unknown tiers fall back to the full ladder so
/// playback still has a chance to succeed.
pub(crate) fn quality_fallback_ladder(requested: &str) -> Vec<&'static str> {
    match NcmQuality::DESCENDING
        .iter()
        .position(|tier| tier.code().eq_ignore_ascii_case(requested))
    {
        Some(idx) => NcmQuality::DESCENDING[idx..]
            .iter()
            .map(|q| q.code())
            .collect(),
        None => NcmQuality::DESCENDING.iter().map(|q| q.code()).collect(),
    }
}

/// Rank of a quality tier in the ladder (0 = best). Lower rank means higher
/// quality. `None` for tiers outside the ladder. Used to compare cached tiers
/// against a requested tier ("at or above requested" == rank <= requested rank).
pub(crate) fn quality_rank(level: &str) -> Option<usize> {
    NcmQuality::DESCENDING
        .iter()
        .position(|tier| tier.code().eq_ignore_ascii_case(level))
}

/// Cached entries may satisfy a request only when their tier is at least as good.
pub(crate) fn cached_quality_ladder(requested: &str) -> Vec<&'static str> {
    let Some(rank) = quality_rank(requested) else {
        return NcmQuality::DESCENDING.iter().map(|q| q.code()).collect();
    };
    NcmQuality::DESCENDING[..=rank]
        .iter()
        .map(|q| q.code())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{cached_quality_ladder, select_quality_batch};
    use futures_util::{stream, StreamExt};
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    #[test]
    fn cached_tiers_are_limited_to_equal_or_higher_quality() {
        assert_eq!(
            cached_quality_ladder("exhigh"),
            ["jymaster", "sky", "jyeffect", "hires", "lossless", "exhigh"]
        );
        assert_eq!(cached_quality_ladder("unknown").len(), 8);
    }

    #[tokio::test]
    async fn preferred_tier_wins_when_lower_tier_finishes_first() {
        let requests = stream::iter([0, 1])
            .map(|index| async move {
                let quality = if index == 0 {
                    tokio::task::yield_now().await;
                    "higher"
                } else {
                    "lower"
                };
                (index, Ok::<_, ()>(Some(quality)))
            })
            .buffer_unordered(2);

        assert_eq!(select_quality_batch(requests, 2).await, Ok(Some("higher")));
    }

    #[tokio::test]
    async fn successful_preferred_tier_drops_a_pending_lower_request() {
        struct MarkDrop(Arc<AtomicBool>);
        impl Drop for MarkDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        let lower_dropped = Arc::new(AtomicBool::new(false));
        let requests = stream::iter([0, 1])
            .map(|index| {
                let lower_dropped = lower_dropped.clone();
                async move {
                    let quality = if index == 0 {
                        tokio::task::yield_now().await;
                        Some("higher")
                    } else {
                        let _mark_drop = MarkDrop(lower_dropped);
                        std::future::pending::<Option<&'static str>>().await
                    };
                    (index, Ok::<_, ()>(quality))
                }
            })
            .buffer_unordered(2);

        assert_eq!(select_quality_batch(requests, 2).await, Ok(Some("higher")));
        assert!(lower_dropped.load(Ordering::Acquire));
    }
}
