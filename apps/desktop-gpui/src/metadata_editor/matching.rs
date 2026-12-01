//! Editor integration: launch matching work, reject stale completion, then update drafts.
use super::*;
mod candidate;
mod preparation;
mod search;
mod view;
pub(super) use search::CandidateMatches;

impl MetadataEditor {
    fn search(&mut self, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        if !self.flush(cx) {
            return;
        }
        let requests = self
            .drafts
            .iter()
            .enumerate()
            .filter(|(i, d)| !d.saved && (self.bulk || *i == self.current))
            .map(|(draft, d)| search::Request {
                draft,
                target: candidate::MatchTarget {
                    title: d.value(Field::Title).to_owned(),
                    artist: d.value(Field::Artist).to_owned(),
                    album: d.value(Field::Album).to_owned(),
                    duration: d.duration,
                },
            })
            .collect();
        let app = self.client.services.clone();
        let generation = self.generation;
        let cancel = self.cancel.clone();
        let work = cx
            .background_executor()
            .spawn(async move { search::search(&app, requests, cancel).await });
        self.task = Some(cx.spawn(async move |this, cx| {
            let results = work.await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                if !this.open || this.generation != generation {
                    return;
                }
                match results {
                    Ok(results) => {
                        for result in results {
                            if let Some(draft) = this.drafts.get_mut(result.draft) {
                                match result.candidates {
                                    Ok(matches) => {
                                        draft.error = matches.entries.is_empty().then_some({
                                            crate::tm!("metadata_editor.no_matching_candidates")
                                        });
                                        draft.matches = Some(matches);
                                    }
                                    Err(error) => {
                                        draft.matches = None;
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
        let Some((candidate, account)) = self
            .drafts
            .get(self.current)
            .and_then(|d| d.matches.as_ref())
            .and_then(|matches| {
                matches
                    .entries
                    .get(index)
                    .cloned()
                    .map(|candidate| (candidate, matches.account))
            })
        else {
            return;
        };
        if !self.flush(cx) {
            return;
        }
        let app = self.client.services.clone();
        let generation = self.generation;
        let current = self.current;
        let cancel = self.cancel.clone();
        let work = cx.background_executor().spawn(async move {
            let patch = preparation::prepare(&app, candidate, account, cancel.clone()).await?;
            let preview = match &patch.cover {
                CoverChange::Replace(bytes) => Some(crate::image_decode::render_image(
                    crate::image_decode::decode(bytes, 300)?,
                )),
                _ => None,
            };
            anyhow::ensure!(
                app.accounts().snapshot()?.result().await?.revision == account,
                crate::tm!("metadata_editor.the_account_changed_match_again")
            );
            cancel.check()?;
            Ok::<_, anyhow::Error>((patch, preview))
        });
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
                            draft.apply_matched_patch(patch);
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
