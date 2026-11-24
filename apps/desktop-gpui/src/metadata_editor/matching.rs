use super::*;
use crate::theme::tokens;
use futures_util::{StreamExt, stream};
use sumi_app::application::ncm::{
    browse::{Entry, Kind},
    types::ResolveNcmTrackLyricsRequest,
};

#[derive(Clone)]
pub(super) struct Candidate {
    id: sumi_app::TrackId,
    name: String,
    artist: String,
    album: String,
    cover: Option<String>,
    duration: f64,
}

impl Candidate {
    fn from_entry(entry: Entry) -> Option<Self> {
        if [&entry.name, &entry.artist, &entry.album]
            .iter()
            .any(|v| v.len() > 4096)
            || entry.cover.as_ref().is_some_and(|v| v.len() > 8192)
        {
            return None;
        }
        Some(Self {
            id: entry.id.track()?,
            name: entry.name,
            artist: entry.artist,
            album: entry.album,
            cover: entry.cover,
            duration: entry.duration,
        })
    }
}

impl MetadataEditor {
    pub(super) fn match_panel(
        &self,
        p: &Presentation,
        disabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let colors = crate::theme::colors(cx);
        let mut panel = div()
            .p(p.unit(12.))
            .rounded(p.unit(8.))
            .bg(crate::controls::tint(colors.ink, 0.03))
            .flex()
            .flex_col()
            .gap(p.unit(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(p.unit(8.))
                    .child(div().flex_1().child(crate::tr!("metadata_editor.match_tags_and_artwork_online")))
                    .child(
                        div()
                            .w(p.unit(96.))
                            .text_size(p.unit(12.))
                            .child(crate::tr!("metadata_editor.netease_music")),
                    )
                    .child(
                        ActionButton::labeled(
                            "tag-match",
                            if self.bulk {
                                crate::tr!("metadata_editor.batch_match")
                            } else {
                                crate::tr!("metadata_editor.match_online")
                            },
                            "",
                            32.,
                        )
                        .disabled(disabled)
                        .on_click(cx.listener(|this, _, _, cx| this.search(cx))),
                    ),
            )
            .child(
                div()
                    .text_size(p.unit(12.))
                    .text_color(crate::controls::tint(colors.ink, 0.5))
                    .child(crate::tr!("metadata_editor.select_a_candidate_to_preview_changes_unselected_tracks_will_s")),
            );
        if let Some(draft) = self.drafts.get(self.current) {
            if let Some(error) = &draft.error {
                panel = panel.child(div().text_color(rgb(tokens::ERROR)).child(error.clone()));
            }
            let mut choices = div()
                .id("tag-candidates")
                .max_h(p.unit(224.))
                .overflow_y_scroll()
                .flex()
                .flex_col();
            for (index, entry) in draft.candidates.iter().enumerate() {
                let image = entry
                    .cover
                    .as_deref()
                    .and_then(|url| self.client.covers.get(url, 40., window));
                choices = choices.child(
                    gpui_kit::base::Button::new(("tag-candidate", index))
                        .accessibility_label(crate::tf!(
                            "metadata_editor.apply_candidate",
                            a0 = entry.name,
                            a1 = entry.artist
                        ))
                        .disabled(disabled)
                        .p(p.unit(8.))
                        .rounded(p.unit(6.))
                        .cursor_pointer()
                        .hover(|s| s.bg(crate::controls::tint(colors.ink, 0.06)))
                        .flex()
                        .items_center()
                        .gap(p.unit(8.))
                        .opacity(if far(draft.duration, entry.duration) {
                            0.45
                        } else {
                            1.
                        })
                        .child(crate::cover_image::zoomed(
                            image,
                            false,
                            40. * p.scale,
                            4.,
                            1.,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(entry.name.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(p.unit(12.))
                                        .text_color(crate::controls::tint(colors.ink, 0.5))
                                        .child(format!("{} · {}", entry.artist, entry.album)),
                                ),
                        )
                        .child(format!(
                            "{}:{:02}",
                            entry.duration.max(0.) as u64 / 60,
                            entry.duration.max(0.) as u64 % 60
                        ))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if this.task.is_none() {
                                this.apply_candidate(index, w, cx);
                            }
                        })),
                );
            }
            panel = panel.child(choices);
        }
        panel
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        if !self.flush(cx) {
            return;
        }
        let queries: Vec<_> = self
            .drafts
            .iter()
            .enumerate()
            .filter(|(i, d)| !d.saved && (self.bulk || *i == self.current))
            .map(|(i, d)| {
                let values = d.values();
                (
                    i,
                    [values[0].clone(), values[1].clone(), values[2].clone()],
                    d.duration,
                )
            })
            .collect();
        let app = self.client.services.clone();
        let generation = self.generation;
        let cancel = self.cancel.clone();
        let result_capacity = queries.len();
        let work = cx.background_executor().spawn(async move {
            let account = app.accounts().snapshot()?.result().await?.revision;
            let app_for_queries = app.clone();
            let cancel_for_queries = cancel.clone();
            let mut searches =
                stream::iter(queries.into_iter().map(move |(index, fields, duration)| {
                    let app = app_for_queries.clone();
                    let cancel = cancel_for_queries.clone();
                    async move {
                        if let Err(error) = cancel.check() {
                            return (index, Err(error));
                        }
                        let query = format!("{} {}", fields[0], fields[1]).trim().to_owned();
                        if query.is_empty() {
                            return (
                                index,
                                Err(sumi_app::application::AppError::InvalidInput(
                                    crate::tr!("metadata_editor.enter_a_title_or_artist_first")
                                        .into(),
                                )),
                            );
                        }
                        let ticket = match app.ncm().search_catalog_with_cancellation(
                            query,
                            Kind::Song,
                            0,
                            cancel.clone(),
                        ) {
                            Ok(ticket) => ticket,
                            Err(error) => return (index, Err(error)),
                        };
                        let mut page = tokio::select! {
                            biased;
                            _ = cancel.cancelled() => {
                                return (index, Err(sumi_app::application::AppError::Cancelled));
                            }
                            result = ticket.result() => match result {
                                Ok(page) => page,
                                Err(error) => return (index, Err(error)),
                            },
                        };
                        page.items
                            .sort_by_cached_key(|entry| rank(entry, &fields, duration));
                        let candidates: Vec<Candidate> = page
                            .items
                            .into_iter()
                            .filter_map(Candidate::from_entry)
                            .take(10)
                            .collect();
                        (index, Ok(candidates))
                    }
                }))
                .buffer_unordered(4);
            let mut results = Vec::with_capacity(result_capacity);
            let mut retained = 0usize;
            while let Some((index, result)) = tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    return Err(sumi_app::application::AppError::Cancelled);
                }
                result = searches.next() => result,
            } {
                if let Ok(candidates) = &result {
                    retained = retained.saturating_add(
                        candidates
                            .iter()
                            .map(|entry| {
                                entry.name.len()
                                    + entry.artist.len()
                                    + entry.album.len()
                                    + entry.cover.as_ref().map_or(0, String::len)
                            })
                            .sum::<usize>(),
                    );
                    if retained > 4 * 1024 * 1024 {
                        return Err(sumi_app::application::AppError::InvalidInput(
                            crate::tr!(
                                "metadata_editor.candidates_exceed_4_mib_select_fewer_tracks"
                            )
                            .into(),
                        ));
                    }
                }
                results.push((index, result));
            }
            results.sort_unstable_by_key(|(index, _)| *index);
            if app.accounts().snapshot()?.result().await?.revision != account {
                return Err(sumi_app::application::AppError::Conflict(
                    crate::tr!("metadata_editor.the_account_changed_match_again").into(),
                ));
            }
            Ok((account, results))
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let results = work.await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                if !this.open || this.generation != generation {
                    return;
                }
                match results {
                    Ok((account, results)) => {
                        for (index, result) in results {
                            if let Some(draft) = this.drafts.get_mut(index) {
                                match result {
                                    Ok(entries) => {
                                        draft.error = entries.is_empty().then(|| {
                                            crate::tr!("metadata_editor.no_matching_candidates")
                                                .into()
                                        });
                                        draft.candidates = entries;
                                        draft.account = Some(account);
                                    }
                                    Err(error) => {
                                        draft.candidates.clear();
                                        draft.account = None;
                                        draft.error = Some(crate::i18n::error(&error));
                                    }
                                }
                            }
                        }
                        // Keep the visible bulk form until an explicit per-track
                        // navigation reloads it; mixed values must never leak.
                    }
                    Err(error) => this.error = Some(crate::i18n::error(&error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn apply_candidate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(candidate) = self
            .drafts
            .get(self.current)
            .and_then(|d| d.candidates.get(index))
            .cloned()
        else {
            return;
        };
        if !self.flush(cx) {
            return;
        }
        let app = self.client.services.clone();
        let generation = self.generation;
        let current = self.current;
        let account = self.drafts[current].account;
        let cancel = self.cancel.clone();
        let work = cx
            .background_executor()
            .spawn(async move { candidate_patch(&app, candidate, account, cancel).await });
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.task = None;
                if !this.open || this.generation != generation || this.current != current {
                    return;
                }
                match result {
                    Ok((patch, preview)) => {
                        if let CoverChange::Replace(bytes) = &patch.cover
                            && this.retained_cover_bytes(Some(current)) + bytes.len()
                                > 16 * 1024 * 1024
                        {
                            this.error = Some(crate::tm!("metadata_editor.batch_artwork_exceeds_16_mib_save_the_current_changes_first"));
                            cx.notify();
                            return;
                        }
                        if let Some(draft) = this.drafts.get_mut(current) {
                            for (index, value) in patch.fields.into_iter().enumerate() {
                                if let Some(value) = value {
                                    draft.patch.fields[index] =
                                        (value != draft.original.values()[index]).then_some(value);
                                }
                            }
                            if !matches!(patch.cover, CoverChange::Keep) {
                                draft.patch.cover = patch.cover;
                            }
                            draft.error = None;
                        }
                        this.bulk = false;
                        if preview.is_some() {
                            this.set_preview(preview, window, cx);
                        }
                        this.load_inputs(window, cx);
                        this.diff_open = true;
                    }
                    Err(error) => this.error = Some(crate::i18n::error(&error).context("metadata_editor.candidate_not_applied", "error")),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

async fn candidate_patch(
    app: &sumi_app::application::AppServices,
    candidate: Candidate,
    expected_account: Option<u64>,
    cancel: Cancellation,
) -> anyhow::Result<(Patch, Option<Arc<RenderImage>>)> {
    let request_cancel = cancel.clone();
    candidate_patch_with(
        app,
        candidate,
        expected_account,
        cancel,
        |song_id, cover| async move {
            let lyrics = app
                .ncm()
                .track_lyrics_with_cancellation(
                    ResolveNcmTrackLyricsRequest { song_id },
                    request_cancel.clone(),
                )?
                .result()
                .await?;
            request_cancel.check()?;
            let artwork = if let Some(url) = cover {
                let artwork = app
                    .assets()
                    .remote_cover(url)?
                    .result()
                    .await?
                    .ok_or_else(|| {
                        anyhow::anyhow!(crate::tm!(
                            "metadata_editor.candidate_artwork_is_unavailable"
                        ))
                    })?;
                Some(artwork.bytes.to_vec())
            } else {
                None
            };
            Ok((lyrics, artwork))
        },
    )
    .await
}

// The provider boundary supplies assets; account/cancellation checks and draft
// construction are identical for real requests and deterministic offline tests.
async fn candidate_patch_with<F, Fut>(
    app: &sumi_app::application::AppServices,
    candidate: Candidate,
    expected_account: Option<u64>,
    cancel: Cancellation,
    fetch: F,
) -> anyhow::Result<(Patch, Option<Arc<RenderImage>>)>
where
    F: FnOnce(sumi_app::TrackId, Option<String>) -> Fut,
    Fut: std::future::Future<
            Output = anyhow::Result<(
                sumi_app::application::ncm::types::ResolvedNcmTrackLyrics,
                Option<Vec<u8>>,
            )>,
        >,
{
    cancel.check()?;
    let account = app.accounts().snapshot()?.result().await?.revision;
    anyhow::ensure!(
        Some(account) == expected_account,
        crate::tr!("metadata_editor.the_account_changed_match_again")
    );
    let (lyrics, artwork) = fetch(candidate.id, candidate.cover).await?;
    cancel.check()?;
    let artwork = artwork
        .map(|bytes| {
            sumi_app::metadata::editor::validate_cover(&bytes).map_err(anyhow::Error::msg)?;
            let image =
                crate::image_decode::render_image(crate::image_decode::decode(&bytes, 300)?);
            Ok::<_, anyhow::Error>((Arc::<[u8]>::from(bytes), image))
        })
        .transpose()?;
    if app.accounts().snapshot()?.result().await?.revision != account {
        anyhow::bail!(crate::tm!(
            "metadata_editor.the_account_changed_match_again"
        ));
    }
    cancel.check()?;
    let mut patch = Patch::default();
    patch.fields[0] = Some(candidate.name);
    patch.fields[1] = Some(candidate.artist);
    patch.fields[2] = Some(candidate.album);
    if !lyrics.lyrics.is_empty() {
        let mut text = String::new();
        use std::fmt::Write;
        for line in lyrics.lyrics {
            let time = (line.time.max(0.) * 100.).round() as u64;
            writeln!(
                &mut text,
                "[{:02}:{:02}.{:02}]{}",
                time / 6000,
                time / 100 % 60,
                time % 100,
                line.text
            )?;
            anyhow::ensure!(
                text.len() <= 256 * 1024,
                crate::tr!("metadata_editor.lyrics_exceed_256_kib")
            );
        }
        patch.fields[8] = Some(text);
    }
    let preview = artwork.map(|(bytes, image)| {
        patch.cover = CoverChange::Replace(bytes);
        image
    });
    patch.validate().map_err(anyhow::Error::msg)?;
    Ok((patch, preview))
}

fn normalize(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| !c.is_whitespace() && !"、&;，,/|()·・-_'\"`~!?？！.。".contains(*c))
        .collect()
}
fn far(local: Option<f64>, remote: f64) -> bool {
    local.is_some_and(|local| local > 0. && remote > 0. && (local - remote).abs() > 20.)
}
fn rank(
    entry: &Entry,
    fields: &[String; 3],
    duration: Option<f64>,
) -> (bool, std::cmp::Reverse<u32>) {
    let mut score = 0;
    for (index, candidate) in [&entry.name, &entry.artist, &entry.album]
        .into_iter()
        .enumerate()
    {
        let target = normalize(&fields[index]);
        let candidate = normalize(candidate);
        if target.is_empty() || candidate.is_empty() {
            continue;
        }
        if target == candidate {
            score += [10, 5, 2][index];
        } else if index < 2 && (target.contains(&candidate) || candidate.contains(&target)) {
            score += [4, 2][index];
        }
    }
    if duration.is_some_and(|local| {
        local > 0. && entry.duration > 0. && (local - entry.duration).abs() <= 5.
    }) {
        score += 3;
    }
    (far(duration, entry.duration), std::cmp::Reverse(score))
}

#[cfg(test)]
mod tests {
    use super::{far, normalize, rank};
    use sumi_app::{TrackId, application::ncm::browse::Entry};

    #[test]
    fn matching_penalizes_wrong_versions_without_automatically_selecting_them() {
        let mut exact = Entry::unresolved(TrackId::Ncm(1));
        exact.name = "Title".into();
        exact.artist = "Artist".into();
        exact.album = "Album".into();
        exact.duration = 180.;
        let fields = ["Title".into(), "Artist".into(), "Album".into()];
        let mut wrong_version = exact.clone();
        wrong_version.duration = 240.;
        assert!(rank(&exact, &fields, Some(180.)) < rank(&wrong_version, &fields, Some(180.)));
        assert!(!far(None, 240.));
        assert!(!far(Some(0.), 240.));
        assert_eq!(normalize(" Artist / 名称 (Live) "), "artist名称live");
    }

    #[test]
    fn candidate_assets_are_atomic_and_reject_late_cancel_or_account_change() {
        use super::{Candidate, candidate_patch_with};
        use futures_lite::future::block_on;
        use sumi_app::application::ncm::types::ResolvedNcmTrackLyrics;
        use sumi_app::application::{AppOptions, AppRuntime, jobs::Cancellation};
        let directory =
            std::env::temp_dir().join(format!("sumi-tag-assets-{:016x}", rand::random::<u64>()));
        let (owner, app) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let mut entry = Entry::unresolved(TrackId::Ncm(1));
        entry.name = "Matched title".into();
        entry.artist = "Matched artist".into();
        entry.album = "Matched album".into();
        let candidate = Candidate::from_entry(entry).unwrap();
        let revision = app
            .accounts()
            .snapshot()
            .unwrap()
            .blocking_result()
            .unwrap()
            .revision;
        let assets = || ResolvedNcmTrackLyrics {
            song_id: TrackId::Ncm(1),
            lyrics: vec![],
        };
        let (patch, preview) = block_on(candidate_patch_with(
            &app,
            candidate.clone(),
            Some(revision),
            Cancellation::default(),
            |_, _| async { Ok((assets(), None)) },
        ))
        .unwrap();
        assert_eq!(patch.fields[0].as_deref(), Some("Matched title"));
        assert_eq!(patch.fields[1].as_deref(), Some("Matched artist"));
        assert_eq!(patch.fields[2].as_deref(), Some("Matched album"));
        assert!(patch.fields[3..].iter().all(Option::is_none));
        assert!(matches!(patch.cover, super::CoverChange::Keep));
        assert!(preview.is_none());
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2, 2)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let bytes = png.into_inner();
        let (with_assets, preview) = block_on(candidate_patch_with(
            &app,
            candidate.clone(),
            Some(revision),
            Cancellation::default(),
            |_, _| async {
                let mut lyrics = assets();
                lyrics.lyrics = sumi_app::application::lyrics::read_lyric_lines_from_payload(
                    &serde_json::json!({"lrc":{"lyric":"[00:01.23]Test line"}}),
                );
                Ok((lyrics, Some(bytes.clone())))
            },
        ))
        .unwrap();
        assert_eq!(
            with_assets.fields[8].as_deref(),
            Some("[00:01.23]Test line\n")
        );
        assert!(
            matches!(with_assets.cover, super::CoverChange::Replace(ref b) if b.as_ref() == bytes)
        );
        assert!(preview.is_some());
        let error = block_on(candidate_patch_with(
            &app,
            candidate.clone(),
            Some(revision),
            Cancellation::default(),
            |_, _| async { anyhow::bail!("cover transport failed") },
        ))
        .err()
        .unwrap();
        assert!(error.to_string().contains("cover transport"));
        let invalid = block_on(candidate_patch_with(
            &app,
            candidate.clone(),
            Some(revision),
            Cancellation::default(),
            |_, _| async { Ok((assets(), Some(vec![1, 2, 3]))) },
        ));
        assert!(invalid.is_err());
        let cancel = Cancellation::default();
        let late = cancel.clone();
        assert!(
            block_on(candidate_patch_with(
                &app,
                candidate.clone(),
                Some(revision),
                cancel,
                |_, _| async {
                    late.cancel();
                    Ok((assets(), None))
                }
            ))
            .is_err()
        );
        let changed = block_on(candidate_patch_with(
            &app,
            candidate,
            Some(revision),
            Cancellation::default(),
            |_, _| async {
                app.accounts().clear()?.result().await?;
                Ok((assets(), None))
            },
        ));
        assert!(changed.err().unwrap().to_string().contains("账号已切换"));
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn stale_account_and_cancelled_candidate_stop_before_provider_io() {
        use super::{Candidate, candidate_patch};
        use sumi_app::application::{AppOptions, AppRuntime, jobs::Cancellation};
        let directory =
            std::env::temp_dir().join(format!("sumi-tag-match-{:016x}", rand::random::<u64>()));
        let (owner, app) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let candidate = Candidate::from_entry(Entry::unresolved(TrackId::Ncm(1))).unwrap();
        let stale = futures_lite::future::block_on(candidate_patch(
            &app,
            candidate.clone(),
            None,
            Cancellation::default(),
        ));
        assert!(stale.err().unwrap().to_string().contains("账号已切换"));
        let cancel = Cancellation::default();
        cancel.cancel();
        let result =
            futures_lite::future::block_on(candidate_patch(&app, candidate, Some(0), cancel));
        assert!(result.is_err());
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}
