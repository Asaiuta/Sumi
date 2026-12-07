//! Durable bookkeeping after file publication. Call only on the ordered control lane.
use super::{DownloadJob, snapshot::FileSnapshot};
use crate::download::Published;
use crate::{app_database::AppDatabase, application::AppError};

pub(super) fn complete_publication(
    database: &AppDatabase,
    files: &FileSnapshot,
    job: &mut DownloadJob,
    published: Published,
) -> Result<(), AppError> {
    let current = database
        .download_job(job.id)
        .map_err(AppError::from)?
        .ok_or_else(|| AppError::Conflict("The download task has changed".into()))?;
    if current.generation != job.generation {
        return Err(AppError::Conflict("The download task has changed".into()));
    }

    // A skipped existing file belongs to someone else. It gets neither a source
    // identity nor an owned-file index entry from this job.
    job.file_path = Some(published.path.clone());
    job.owned_files = published.owned;
    append_warning(&mut job.warning, published.warning);
    if !job.owned_files.is_empty()
        && let Err(error) = database.record_online_track_source(
            &published.path.to_string_lossy(),
            job.track.track_id,
            None,
        )
    {
        append_warning(
            &mut job.warning,
            Some(format!(
                "Audio saved, but source registration failed: {error}"
            )),
        );
    }
    job.complete();
    let receipt = database
        .store_download(job)
        .map_err(AppError::from)?
        .ok_or_else(|| AppError::Conflict("The download task has changed".into()))?;
    if !job.owned_files.is_empty() {
        files.invalidate(std::iter::once(job.track.track_id).chain(receipt.replaced_track));
    }
    Ok(())
}

fn append_warning(warning: &mut Option<String>, next: Option<String>) {
    if let Some(next) = next {
        match warning {
            Some(previous) => {
                previous.push('；');
                previous.push_str(&next);
            }
            None => *warning = Some(next),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::downloads::files;
    use crate::application::jobs::Cancellation;
    use crate::download::{DownloadSettings, DownloadTrack, FileName, Overwrite, Status};
    use crate::stream_quality::{NcmQuality, StreamQuality};

    #[test]
    fn completion_keeps_audio_and_all_warnings_when_source_registration_fails() {
        let directory = std::env::temp_dir().join(format!(
            "sumi-download-completion-{}",
            rand::random::<u64>()
        ));
        let database = AppDatabase::open(directory.join("jobs.sqlite3")).unwrap();
        crate::application::downloads::enqueue_downloads(
            &database,
            vec![DownloadTrack {
                track_id: crate::TrackId::Ncm(42),
                title: "Song".into(),
                artist: "Artist".into(),
                album: "Album".into(),
                cover_url: None,
                duration_secs: None,
                download_max_level: None,
                provider_metadata: crate::track_metadata::ProviderTrackMetadata::Ncm,
            }],
            DownloadSettings {
                dir: Some(directory.clone()),
                file_name: FileName::Title,
                overwrite: Overwrite::Skip,
                ..Default::default()
            },
            None,
        )
        .unwrap();
        let mut job = database.claim_download(None).unwrap().unwrap();
        job.actual_quality = Some(StreamQuality::Ncm(NcmQuality::Lossless));
        let part = directory.join("audio.part");
        std::fs::write(&part, b"ID3audio").unwrap();
        std::fs::write(directory.join("Song.lrc"), "user lyrics").unwrap();
        let published = files::publish(
            &job,
            &part,
            "mp3",
            &Default::default(),
            &[("lrc".into(), "downloaded lyrics".into())],
            &Cancellation::default(),
            |_| Ok(()),
        )
        .unwrap();
        let sidecar_warning = published.warning.clone().unwrap();
        let output = published.path.clone();
        job.warning = Some("metadata warning".into());
        let connection = rusqlite::Connection::open(database.db_path()).unwrap();
        connection
            .execute_batch(
                "CREATE TRIGGER reject_source BEFORE INSERT ON online_track_sources
             BEGIN SELECT RAISE(FAIL, 'source registration fixture'); END;",
            )
            .unwrap();
        drop(connection);

        complete_publication(&database, &FileSnapshot::default(), &mut job, published).unwrap();
        let saved = database.download_job(job.id).unwrap().unwrap();
        assert_eq!(saved.status, Status::Done);
        assert!(saved.status.error().is_none());
        let warning = saved.warning.unwrap();
        assert!(warning.contains("metadata warning"));
        assert!(warning.contains(&sidecar_warning));
        assert!(warning.contains("source registration failed"));
        assert_eq!(std::fs::read(&output).unwrap(), b"ID3audio");
        assert_eq!(
            std::fs::read_to_string(directory.join("Song.lrc")).unwrap(),
            "user lyrics"
        );
        assert!(
            database
                .online_track_source_for_path(&output.to_string_lossy())
                .unwrap()
                .is_none()
        );
        assert_eq!(
            crate::application::downloaded_files::available_files(&database)
                .unwrap()
                .len(),
            1
        );
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn skipping_an_existing_file_never_claims_its_online_identity() {
        let database = AppDatabase::in_memory().unwrap();
        crate::application::downloads::enqueue_downloads(
            &database,
            vec![DownloadTrack {
                track_id: crate::TrackId::Ncm(42),
                title: "Song".into(),
                artist: "Artist".into(),
                album: "Album".into(),
                cover_url: None,
                duration_secs: None,
                download_max_level: None,
                provider_metadata: crate::track_metadata::ProviderTrackMetadata::Ncm,
            }],
            DownloadSettings::default(),
            None,
        )
        .unwrap();
        let mut job = database.claim_download(None).unwrap().unwrap();
        job.actual_quality = Some(StreamQuality::Ncm(NcmQuality::Lossless));
        let directory =
            std::env::temp_dir().join(format!("sumi-skipped-download-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("existing-song.mp3");
        std::fs::write(&path, b"unrelated audio").unwrap();
        complete_publication(
            &database,
            &FileSnapshot::default(),
            &mut job,
            Published {
                path: path.clone(),
                owned: vec![],
                warning: Some("already exists".into()),
            },
        )
        .unwrap();
        assert_eq!(job.status, Status::Done);
        assert_eq!(job.warning.as_deref(), Some("already exists"));
        assert!(
            database
                .online_track_source_for_path(&path.to_string_lossy())
                .unwrap()
                .is_none()
        );
        assert!(
            crate::application::downloaded_files::available_files(&database)
                .unwrap()
                .is_empty()
        );
        // A historical Skip is not proof of a reusable download. A new request
        // reaches publication, where the current destination decides collisions.
        let settings = DownloadSettings {
            dir: Some(directory.join("new-destination")),
            overwrite: Overwrite::Skip,
            ..job.settings
        };
        let result =
            super::super::enqueue_downloads(&database, vec![job.track], settings, None).unwrap();
        assert_eq!((result.added, result.existing), (1, 0));
        std::fs::remove_dir_all(directory).unwrap();
    }
}
