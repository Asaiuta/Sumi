//! Optional NetEase catalog mapping for an already recognized song.
use super::{AppError, NcmService, resolution};
use crate::application::jobs::{Cancellation, Ticket};

impl NcmService {
    pub(crate) fn map_recognized_track(
        &self,
        title: String,
        artist: String,
        cancel: Cancellation,
    ) -> Result<Ticket<Option<crate::TrackId>>, AppError> {
        self.0
            .perform_cancellable(cancel, move |context| async move {
                resolution::search_ncm_song_for_metadata(&context, &title, Some(&artist), 20).await
            })
    }
}
