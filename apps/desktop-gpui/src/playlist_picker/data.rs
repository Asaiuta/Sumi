pub use crate::playlists::data::Playlist;
use crate::selection::TrackRef;
use anyhow::{Context, Result, ensure};
use sumi_application::application::AppServices;

#[derive(Clone)]
pub enum Target {
    Local(Vec<String>),
    Online {
        user: u64,
        ids: Vec<sumi_application::TrackId>,
    },
}
impl Target {
    pub fn from_selection(ids: Vec<TrackRef>, user: Option<u64>) -> Result<Self> {
        ensure!(
            !ids.is_empty(),
            crate::tr!("playlist_picker.select_a_track")
        );
        ensure!(
            ids.iter().all(TrackRef::supports_playlist_addition),
            crate::tm!("playlist_picker.unsupported_track_provider")
        );
        if matches!(ids[0], TrackRef::Local(_)) {
            let mut local = Vec::with_capacity(ids.len());
            for id in ids {
                let TrackRef::Local(id) = id else {
                    anyhow::bail!(crate::tm!(
                        "playlist_picker.local_and_online_tracks_cannot_be_mixed"
                    ));
                };
                local.push(id);
            }
            Ok(Self::Local(local))
        } else {
            let user = user.context(crate::tm!("actions.sign_in_to_your_music_service_first"))?;
            let mut remote = Vec::with_capacity(ids.len());
            for id in ids {
                let TrackRef::Online(id) = id else {
                    anyhow::bail!(crate::tm!(
                        "playlist_picker.local_and_online_tracks_cannot_be_mixed"
                    ));
                };
                remote.push(id);
            }
            Ok(Self::Online { user, ids: remote })
        }
    }
    pub fn online(&self) -> bool {
        matches!(self, Self::Online { .. })
    }
}

pub enum Job {
    Load,
    Create {
        name: String,
        user: Option<u64>,
        private: bool,
    },
    Add(String),
}
pub enum Outcome {
    Listed(Vec<Playlist>),
    Created { id: String, user: Option<u64> },
    Added,
}

pub async fn run(app: &AppServices, target: &Target, job: Job) -> Result<Outcome> {
    match job {
        Job::Load => Ok(Outcome::Listed(
            crate::playlists::data::list(
                app,
                match target {
                    Target::Local(_) => None,
                    Target::Online { user, .. } => Some(*user),
                },
            )
            .await?
            .owned,
        )),
        Job::Create {
            name,
            user,
            private,
        } => {
            let name = name.trim().to_owned();
            ensure!(
                !name.is_empty(),
                crate::tr!("playlist_picker.enter_a_playlist_name")
            );
            let id = match user {
                None => {
                    app.library()
                        .create_playlist(name, None)?
                        .result()
                        .await?
                        .playlist_id
                }
                Some(user) => app
                    .ncm_playlists()
                    .create_online_playlist(user, name, private)?
                    .result()
                    .await?
                    .to_string(),
            };
            Ok(Outcome::Created { id, user })
        }
        Job::Add(id) => {
            match target {
                Target::Local(ids) => {
                    app.library()
                        .add_playlist_items(id, ids.clone())?
                        .result()
                        .await?;
                }
                Target::Online { user, ids } => {
                    app.ncm_playlists()
                        .add_online_playlist_tracks(
                            *user,
                            id.parse()
                                .context(crate::tm!("playlist_picker.invalid_playlist_id"))?,
                            ids.clone(),
                        )?
                        .result()
                        .await?;
                }
            }
            Ok(Outcome::Added)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Target, TrackRef};
    use sumi_application::TrackId;

    #[test]
    fn playlist_targets_reject_online_providers_without_playlist_support() {
        assert!(matches!(
            Target::from_selection(vec![TrackRef::Local("local-id".into())], None),
            Ok(Target::Local(_))
        ));
        assert!(matches!(
            Target::from_selection(vec![TrackRef::Online(TrackId::Ncm(42))], Some(7)),
            Ok(Target::Online { user: 7, .. })
        ));
        for id in [TrackId::Qq(*b"001qvvgF38HVc4"), TrackId::Kugou([0; 16])] {
            assert!(Target::from_selection(vec![TrackRef::Online(id)], Some(7)).is_err());
        }
    }
}
