use super::*;
use sumi_application::application::{
    catalog::CatalogTrack, ncm::daily::DailyRequest, queue::QueueAction,
};

pub(super) struct OnlineHero {
    pub user: u64,
    pub revision: u64,
    pub liked: bool,
    pub total: usize,
    pub tracks: Vec<CatalogTrack>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HeroSource {
    Local,
    DailyRecommendations,
    OnlineLikes,
}

impl HomeView {
    pub(super) fn load_hero(&mut self, cx: &mut Context<Self>) {
        if !self.active {
            return;
        }
        let Some((generation, ())) = self.hero_lane.start() else {
            return;
        };
        let app = self.client.services.clone();
        let local = !self.hero.is_empty();
        let likes = self.client.online_likes.snapshot();
        let work = cx.background_executor().spawn(async move {
            let account = app.accounts().snapshot()?.result().await?;
            let Some(user) = account.active_user_id.map(|id| id as u64) else {
                return Ok(None);
            };
            let mut sources = vec![HeroSource::DailyRecommendations, HeroSource::OnlineLikes];
            if local {
                sources.push(HeroSource::Local);
            }
            sources.shuffle(&mut rand::thread_rng());
            let mut error = None;
            for source in sources {
                let result = match source {
                    HeroSource::Local => return Ok(None),
                    HeroSource::DailyRecommendations => app
                        .ncm()
                        .daily_recommendations(DailyRequest {
                            user_id: user,
                            account_revision: account.revision,
                            day: None,
                            refresh: false,
                        })?
                        .result()
                        .await
                        .map(|data| (data.tracks.len(), data.tracks)),
                    HeroSource::OnlineLikes
                        if likes.user == Some(user)
                            && likes.account_revision == account.revision
                            && !likes.ordered.is_empty() =>
                    {
                        // Retain a bounded preview; remaining identities resolve only when played.
                        let ids = likes.ordered.iter().take(50).copied().collect();
                        app.ncm_catalog()
                            .account_song_details((user, account.revision), ids)?
                            .result()
                            .await
                            .map(|tracks| (likes.ordered.len(), tracks))
                    }
                    HeroSource::OnlineLikes => continue,
                };
                match result {
                    Ok((total, mut tracks)) if !tracks.is_empty() => {
                        let start = rand::random::<usize>() % tracks.len();
                        tracks.rotate_left(start);
                        return Ok(Some(OnlineHero {
                            user,
                            revision: account.revision,
                            liked: source == HeroSource::OnlineLikes,
                            total,
                            tracks,
                        }));
                    }
                    Ok(_) => {}
                    Err(failed) => error = Some(failed),
                }
            }
            match error {
                Some(error) => Err(error),
                None => Ok(None),
            }
        });
        self.hero_task = Some(cx.spawn(async move |this, cx| {
            let result: Result<Option<OnlineHero>, sumi_application::application::AppError> =
                work.await;
            let _ = this.update(cx, |this, cx| {
                this.hero_task = None;
                this.sync_account(cx);
                if this.hero_lane.finish(generation) {
                    match result {
                        Ok(hero) => this.online_hero = hero,
                        Err(error) => {
                            this.online_hero = None;
                            crate::feedback::show(crate::i18n::error(&error), true, cx);
                        }
                    }
                    cx.notify();
                }
                this.load_hero(cx);
            });
        }));
    }

    pub(super) fn play_online_hero(&mut self, index: usize, append: bool, cx: &mut Context<Self>) {
        if self.hero_action.is_some() {
            return;
        }
        let Some(hero) = &self.online_hero else {
            return;
        };
        let (user, revision) = (hero.user, hero.revision);
        let mut tracks = hero.tracks.clone();
        let likes = hero.liked.then(|| self.client.online_likes.snapshot());
        let client = self.client.clone();
        let generation = client.begin_online_preparation();
        let work = cx.background_executor().spawn(async move {
            if let Some(likes) = likes.filter(|likes| likes.user == Some(user)) {
                let known: std::collections::HashSet<_> =
                    tracks.iter().map(|track| track.id).collect();
                tracks.extend(
                    likes
                        .ordered
                        .iter()
                        .filter(|id| !known.contains(id))
                        .copied()
                        .map(CatalogTrack::unresolved),
                );
            }
            if !client.online_preparation_current(generation) {
                return Ok(());
            }
            client
                .services
                .queue()
                .queue_tracks(
                    tracks
                        .into_iter()
                        .map(CatalogTrack::into_queue_track)
                        .collect(),
                    Some(
                        sumi_application::application::ncm::types::NcmAccountIdentity {
                            user_id: Some(user),
                            revision,
                        },
                    ),
                    if append {
                        QueueAction::Next
                    } else {
                        QueueAction::Play(index)
                    },
                )?
                .result()
                .await
        });
        self.hero_action = Some(cx.spawn(async move |this, cx| {
            let result: Result<(), sumi_application::application::AppError> = work.await;
            let _ = this.update(cx, |this, cx| {
                this.hero_action = None;
                if let Err(error) = result {
                    crate::feedback::show(crate::i18n::error(&error), true, cx);
                }
            });
        }));
    }
}
