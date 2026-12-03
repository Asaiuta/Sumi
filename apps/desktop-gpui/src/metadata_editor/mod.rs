//! One dialog owns bounded drafts; only the application service writes files.
use crate::{
    controls::ActionButton,
    modal::{FocusRestore, Presentation},
    service_adapter::Client,
};
use gpui_kit::{
    base::input::TextareaState,
    component::input::{InputEvent, InputState},
    prelude::FluentBuilder,
    *,
};
use std::sync::Arc;
use sumi_application::{
    application::{
        jobs::Cancellation,
        library::tag_edit::{Edit, SaveState},
    },
    metadata::editor::{CoverChange, Field, Fields, MAX_BATCH, Patch, Snapshot, Version},
};

mod matching;
mod view;

pub fn supports_file(path: &str) -> bool {
    std::path::Path::new(path).is_absolute()
        && !path.contains(sumi_application::cue_sheet::VIRTUAL_SOURCE_MARKER)
}

struct Draft {
    id: String,
    version: Version,
    path: String,
    format: String,
    original: Fields,
    patch: Patch,
    matches: Option<matching::CandidateMatches>,
    duration: Option<f64>,
    error: Option<crate::i18n::Message>,
    saved: bool,
    index_pending: bool,
}
impl Draft {
    fn value(&self, field: Field) -> &str {
        self.patch.fields[field.index()]
            .as_deref()
            .unwrap_or(self.original.values()[field.index()])
    }
    fn values(&self) -> [String; 9] {
        std::array::from_fn(|i| self.value(Field::ALL[i]).to_owned())
    }

    fn apply_matched_patch(&mut self, patch: Patch) {
        for (index, value) in patch.fields.into_iter().enumerate() {
            if let Some(value) = value {
                self.patch.fields[index] =
                    (value != self.original.values()[index]).then_some(value);
            }
        }
        if !matches!(patch.cover, CoverChange::Keep) {
            self.patch.cover = patch.cover;
        }
        self.error = None;
    }
}

fn track_error(track: String, error: crate::i18n::Message) -> crate::i18n::Message {
    crate::i18n::Message::Formatted(
        "metadata_editor.track_error",
        vec![("track", track.into()), ("error", error)],
    )
}

pub struct MetadataEditor {
    client: Arc<Client>,
    open: bool,
    drafts: Vec<Draft>,
    current: usize,
    bulk: bool,
    inputs: [Entity<InputState>; 8],
    lyrics: Entity<TextareaState>,
    touched: [bool; 9],
    loaded: [String; 9],
    setting_inputs: bool,
    cover: CoverChange,
    preview: Option<Arc<RenderImage>>,
    focus: FocusHandle,
    restore: FocusRestore,
    task: Option<Task<()>>,
    saving: bool,
    generation: u64,
    cancel: Cancellation,
    error: Option<crate::i18n::Message>,
    diff_open: bool,
    _inputs: Vec<Subscription>,
    _covers: Task<()>,
}

impl MetadataEditor {
    fn retained_cover_bytes(&self, replacing: Option<usize>) -> usize {
        let mut seen = std::collections::HashSet::new();
        self.drafts
            .iter()
            .enumerate()
            .filter(|(i, _)| replacing != Some(*i))
            .filter_map(|(_, draft)| match &draft.patch.cover {
                CoverChange::Replace(bytes) if seen.insert(bytes.as_ptr()) => Some(bytes.len()),
                _ => None,
            })
            .sum()
    }
    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let inputs = std::array::from_fn(|index| {
            let limit = Field::ALL[index].text_limit();
            cx.new(|cx| InputState::new(window, cx).validate(move |text, _| text.len() <= limit))
        });
        let lyrics = cx.new(|cx| TextareaState::new(window, cx).rows(6));
        let mut subscriptions: Vec<_> = inputs
            .iter()
            .enumerate()
            .map(|(i, input)| {
                cx.subscribe(input, move |this: &mut Self, _, event, cx| {
                    if !this.setting_inputs
                        && matches!(event, InputEvent::Change)
                        && this.inputs[i].read(cx).value().as_str() != this.loaded[i]
                    {
                        this.touched[i] = true;
                        this.diff_open = false;
                        cx.notify();
                    }
                })
            })
            .collect();
        subscriptions.push(cx.subscribe(&lyrics, |this: &mut Self, _, event, cx| {
            if !this.setting_inputs
                && matches!(event, InputEvent::Change)
                && this.lyrics.read(cx).value().as_str() != this.loaded[Field::Lyrics.index()]
            {
                this.touched[Field::Lyrics.index()] = true;
                this.diff_open = false;
                cx.notify();
            }
        }));
        cx.on_release(|this, cx| {
            this.cancel.cancel();
            if let Some(image) = this.preview.take() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        let updates = client.updates.subscribe(crate::updates::COVERS);
        let covers = crate::updates::observe(updates, cx, |this, cx| {
            if this.open {
                cx.notify();
            }
        });
        Self {
            client,
            open: false,
            drafts: Vec::new(),
            current: 0,
            bulk: false,
            inputs,
            lyrics,
            touched: [false; 9],
            loaded: Default::default(),
            setting_inputs: false,
            cover: CoverChange::Keep,
            preview: None,
            focus: cx.focus_handle(),
            restore: FocusRestore::default(),
            task: None,
            saving: false,
            generation: 0,
            cancel: Cancellation::default(),
            error: None,
            diff_open: false,
            _inputs: subscriptions,
            _covers: covers,
        }
    }

    pub fn open(&mut self, ids: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() || self.open {
            return;
        }
        if ids.is_empty() || ids.len() > MAX_BATCH {
            crate::feedback::show(
                crate::tm!("metadata_editor.select_1_200_local_tracks_to_edit"),
                true,
                cx,
            );
            return;
        }
        self.generation += 1;
        self.cancel = Cancellation::default();
        self.open = true;
        self.drafts.clear();
        self.current = 0;
        self.error = None;
        self.diff_open = false;
        self.bulk = ids.len() > 1;
        self.restore.capture(window, cx);
        window.focus(&self.focus, cx);
        self.set_preview(None, window, cx);
        let app = self.client.services.clone();
        let snapshot = self.client.state.snapshot();
        let catalog = &snapshot.catalog;
        let durations: std::collections::HashMap<_, _> = ids
            .iter()
            .filter_map(|id| {
                catalog
                    .collections
                    .media_indices
                    .get(id)
                    .map(|&index| (id.clone(), catalog.library.tracks[index].duration_secs))
            })
            .collect();
        let generation = self.generation;
        let cancel = self.cancel.clone();
        let work = cx.background_executor().spawn(async move {
            let mut drafts = Vec::with_capacity(ids.len());
            let mut image = None;
            let mut bytes = 0;
            let mut errors = Vec::new();
            for id in ids {
                cancel.check()?;
                let result = async { app.library().read_tags(id.clone())?.result().await }.await;
                match result {
                    Ok(Snapshot {
                        media_id,
                        path,
                        version,
                        format,
                        fields,
                        cover,
                    }) => {
                        bytes += fields.values().iter().map(|s| s.len()).sum::<usize>();
                        if bytes > 16 * 1024 * 1024 {
                            anyhow::bail!(crate::tm!(
                                "metadata_editor.batch_tags_exceed_16_mib_select_fewer_tracks"
                            ));
                        }
                        if drafts.is_empty() {
                            image = cover
                                .and_then(|bytes| crate::image_decode::decode(&bytes, 300).ok())
                                .map(crate::image_decode::render_image);
                        }
                        let duration = durations.get(&media_id).copied().flatten();
                        drafts.push(Draft {
                            id: media_id,
                            path: path.to_string_lossy().into_owned(),
                            version,
                            format,
                            original: fields,
                            patch: Patch::default(),
                            matches: None,
                            duration,
                            error: None,
                            saved: false,
                            index_pending: false,
                        });
                    }
                    Err(error) => errors.push(track_error(id, crate::i18n::error(&error))),
                }
            }
            Ok::<_, anyhow::Error>((drafts, image, errors))
        });
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.task = None;
                if this.generation != generation || !this.open {
                    return;
                }
                match result {
                    Ok((drafts, image, errors)) => {
                        this.drafts = drafts;
                        this.set_preview(image, window, cx);
                        if !errors.is_empty() {
                            this.error = Some(crate::i18n::Message::joined(errors, "\n"));
                        }
                        this.load_inputs(window, cx);
                    }
                    Err(error) => this.error = Some(crate::i18n::error(&error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn set_preview(
        &mut self,
        image: Option<Arc<RenderImage>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(old) = self.preview.take() {
            cx.drop_image(old, Some(window));
        }
        self.preview = image;
    }

    fn load_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.drafts.get(self.current) else {
            return;
        };
        let mut values = draft.values();
        if self.bulk {
            for (i, value) in values.iter_mut().enumerate() {
                if self
                    .drafts
                    .iter()
                    .any(|d| d.value(Field::ALL[i]) != value.as_str())
                {
                    value.clear();
                }
            }
        }
        self.setting_inputs = true;
        self.loaded = values.clone();
        for (input, value) in self.inputs.iter().zip(&values) {
            input.update(cx, |s, cx| s.set_value(value.clone(), window, cx));
        }
        self.lyrics.update(cx, |s, cx| {
            s.set_value(values[Field::Lyrics.index()].clone(), window, cx)
        });
        self.setting_inputs = false;
        self.touched = [false; 9];
        self.cover = CoverChange::Keep;
        cx.notify();
    }

    fn input_values(&self, cx: &App) -> [String; 9] {
        std::array::from_fn(|i| {
            if Field::ALL[i] == Field::Lyrics {
                self.lyrics.read(cx).value().to_string()
            } else {
                self.inputs[i].read(cx).value().to_string()
            }
        })
    }
    fn flush(&mut self, cx: &mut Context<Self>) -> bool {
        let values = self.input_values(cx);
        if values[Field::Lyrics.index()].len() > Field::Lyrics.text_limit() {
            self.error = Some(crate::tm!("metadata_editor.lyrics_exceed_256_kib"));
            cx.notify();
            return false;
        }
        // Check the resulting batch before cloning a large lyrics edit into
        // every draft. This is the same retained-input budget as the service.
        let text_bytes: usize = self
            .drafts
            .iter()
            .enumerate()
            .map(|(index, draft)| {
                if draft.saved {
                    return 0;
                }
                (0..Field::ALL.len())
                    .map(|i| {
                        if (self.bulk || index == self.current) && self.touched[i] {
                            if values[i] == draft.original.values()[i] {
                                0
                            } else {
                                values[i].len()
                            }
                        } else {
                            draft.patch.fields[i].as_ref().map_or(0, String::len)
                        }
                    })
                    .sum::<usize>()
            })
            .sum();
        if text_bytes > 16 * 1024 * 1024 {
            self.error = Some(crate::tm!(
                "metadata_editor.draft_tags_exceed_16_mib_select_fewer_tracks_or_shorten_the_ly"
            ));
            cx.notify();
            return false;
        }
        for (index, draft) in self.drafts.iter_mut().enumerate() {
            if draft.saved || (!self.bulk && index != self.current) {
                continue;
            }
            for (i, value) in values.iter().enumerate() {
                if self.touched[i] {
                    draft.patch.fields[i] =
                        (value != draft.original.values()[i]).then(|| (*value).clone());
                }
            }
            if !matches!(self.cover, CoverChange::Keep) {
                draft.patch.cover = self.cover.clone();
            }
        }
        self.loaded = values;
        self.cover = CoverChange::Keep;
        true
    }

    fn toggle_field(&mut self, field: Field, cx: &mut Context<Self>) {
        let index = field.index();
        if self.task.is_some() {
            return;
        }
        self.touched[index] = !self.touched[index];
        if !self.touched[index] {
            for draft in self.drafts.iter_mut().filter(|d| !d.saved) {
                draft.patch.fields[index] = None;
            }
        }
        self.diff_open = false;
        cx.notify();
    }

    fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() || index >= self.drafts.len() {
            return;
        }
        if !self.flush(cx) {
            return;
        }
        self.bulk = false;
        self.current = index;
        self.set_preview(None, window, cx);
        self.load_inputs(window, cx);
        self.load_preview(window, cx);
    }

    fn load_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.current;
        let Some(draft) = self.drafts.get(index) else {
            return;
        };
        let id = draft.id.clone();
        let cover = draft.patch.cover.clone();
        let version = draft.version.clone();
        let generation = self.generation;
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            let bytes = match cover {
                CoverChange::Keep => {
                    let snapshot = app.library().read_tags(id)?.result().await?;
                    if snapshot.version != version {
                        anyhow::bail!(crate::tm!(
                            "metadata_editor.the_file_changed_reopen_the_editor"
                        ));
                    }
                    snapshot.cover
                }
                CoverChange::Remove => None,
                CoverChange::Replace(bytes) => Some(bytes),
            };
            Ok::<_, anyhow::Error>(
                bytes
                    .and_then(|b| crate::image_decode::decode(&b, 300).ok())
                    .map(crate::image_decode::render_image),
            )
        });
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.task = None;
                if !this.open || this.generation != generation || this.current != index {
                    return;
                }
                match result {
                    Ok(image) => this.set_preview(image, window, cx),
                    Err(error) => this.error = Some(crate::i18n::error(&error)),
                }
                cx.notify();
            });
        }));
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.cancel.cancel();
        self.open = false;
        self.generation += 1;
        self.restore.restore_if_owned_by(&self.focus, window, cx);
        cx.notify();
    }

    fn reset_drafts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        for (i, draft) in self.drafts.iter_mut().enumerate() {
            if !draft.saved && (self.bulk || i == self.current) {
                draft.patch = Patch::default();
                draft.error = None;
            }
        }
        self.touched = [false; 9];
        self.cover = CoverChange::Keep;
        self.error = None;
        self.diff_open = false;
        self.set_preview(None, window, cx);
        self.load_inputs(window, cx);
        self.load_preview(window, cx);
    }

    fn repair_index(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        let ids: Vec<_> = self
            .drafts
            .iter()
            .filter(|d| d.index_pending)
            .map(|d| d.id.clone())
            .collect();
        let app = self.client.services.clone();
        self.saving = true;
        let work = cx.background_executor().spawn(async move {
            let mut results = Vec::with_capacity(ids.len());
            for id in ids {
                let result =
                    async { app.library().refresh_tag_index(id.clone())?.result().await }.await;
                results.push((id, result));
            }
            results
        });
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let results = work.await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.task = None;
                this.saving = false;
                for (id, result) in results {
                    if let Some(draft) = this.drafts.iter_mut().find(|d| d.id == id) {
                        draft.index_pending = result.is_err();
                        draft.error = result.err().map(|e| {
                            crate::i18n::error(&e)
                                .context("metadata_editor.file_saved_index_repair_pending", "e")
                        });
                    }
                }
                let errors: Vec<_> = this.drafts.iter().filter_map(|d| d.error.clone()).collect();
                this.error =
                    (!errors.is_empty()).then(|| crate::i18n::Message::joined(errors, "\n"));
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() || !self.open {
            return;
        }
        if !self.flush(cx) {
            return;
        }
        let edits: Vec<_> = self
            .drafts
            .iter()
            .filter(|d| !d.saved && !d.patch.is_empty())
            .map(|d| Edit {
                media_id: d.id.clone(),
                version: d.version.clone(),
                patch: d.patch.clone(),
            })
            .collect();
        if edits.is_empty() {
            self.close(window, cx);
            return;
        }
        if let Some(error) = edits.iter().find_map(|e| e.patch.validate().err()) {
            self.error = Some(crate::i18n::error(&error));
            cx.notify();
            return;
        }
        if self.drafts.len() > 1 && !self.diff_open {
            self.diff_open = true;
            cx.notify();
            return;
        }
        let app = self.client.services.clone();
        let cancel = self.cancel.clone();
        self.error = None;
        self.saving = true;
        let work = cx
            .background_executor()
            .spawn(async move { app.library().save_tags(edits, cancel)?.result().await });
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ =
                this.update_in(cx, |this, window, cx| {
                    this.task = None;
                    this.saving = false;
                    match result {
                        Ok(results) => {
                            let mut errors = Vec::new();
                            for result in results {
                                if let Some(draft) =
                                    this.drafts.iter_mut().find(|d| d.id == result.media_id)
                                {
                                    match result.state {
                                        SaveState::Saved => {
                                            draft.saved = true;
                                            draft.error = None;
                                        }
                                        SaveState::FileSavedIndexPending(error) => {
                                            draft.saved = true;
                                            draft.index_pending = true;
                                            draft.error = Some(crate::i18n::error(&error).context(
                                            "metadata_editor.file_saved_index_repair_pending_377",
                                            "error",
                                        ));
                                        }
                                        SaveState::Failed(error) => {
                                            draft.error = Some(crate::i18n::error(&error))
                                        }
                                    }
                                    if let Some(error) = &draft.error {
                                        errors.push(track_error(
                                            draft.original.title.clone(),
                                            error.clone(),
                                        ));
                                    }
                                    if let Some(error) = result.playback_error {
                                        errors.push(crate::i18n::error(&error).context(
                                            "metadata_editor.playback_restoration",
                                            "error",
                                        ));
                                    }
                                }
                            }
                            if errors.is_empty() {
                                this.close(window, cx);
                                crate::feedback::show(
                                    crate::tm!("metadata_editor.metadata_saved"),
                                    false,
                                    cx,
                                );
                            } else {
                                this.error = Some(crate::i18n::Message::joined(errors, "\n"));
                            }
                        }
                        Err(error) => this.error = Some(crate::i18n::error(&error)),
                    }
                    cx.notify();
                });
        }));
        cx.notify();
    }

    fn choose_cover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(crate::tr!("metadata_editor.choose_jpeg_png_artwork_up_to_5_mib").into()),
        });
        let generation = self.generation;
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let paths = prompt.await;
            let result = match paths {
                Ok(Ok(Some(paths))) => {
                    let path = paths.into_iter().next();
                    cx.background_executor()
                        .spawn(async move {
                            use std::io::Read;
                            let path = path.ok_or(crate::tm!("metadata_editor.no_file_selected"))?;
                            let mut bytes = Vec::new();
                            std::fs::File::open(path)?
                                .take((sumi_application::metadata::editor::MAX_COVER_BYTES + 1) as u64)
                                .read_to_end(&mut bytes)?;
                            sumi_application::metadata::editor::validate_cover(&bytes).map_err(anyhow::Error::msg)?;
                            let image = crate::image_decode::decode(&bytes, 300)
                                .map(crate::image_decode::render_image)?;
                            Ok::<_, anyhow::Error>(Some((Arc::<[u8]>::from(bytes), image)))
                        })
                        .await
                }
                Ok(Err(error)) => Err(error),
                _ => Ok(None),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.task = None;
                if !this.open || this.generation != generation {
                    return;
                }
                match result {
                    Ok(Some((bytes, image))) => {
                        if !this.bulk
                            && this.retained_cover_bytes(Some(this.current)) + bytes.len()
                                > 16 * 1024 * 1024
                        {
                            this.error = Some(crate::tm!("metadata_editor.batch_artwork_exceeds_16_mib_save_the_current_changes_first"));
                            cx.notify();
                            return;
                        }
                        this.cover = CoverChange::Replace(bytes);
                        this.diff_open = false;
                        this.set_preview(Some(image), window, cx);
                    }
                    Ok(None) => {}
                    Err(error) => this.error = Some(crate::i18n::error(&error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn retained_batch_errors_render_nested_messages_at_the_current_locale() {
        let error = super::track_error(
            "song.flac".into(),
            crate::tm!("metadata_editor.select_1_200_local_tracks_to_edit"),
        );
        let batch = crate::i18n::Message::joined(vec![error.clone(), error], "\n");
        let english = batch.render(crate::i18n::Locale::English);
        let chinese = batch.render(crate::i18n::Locale::Chinese);
        assert_ne!(english, chinese);
        assert_eq!(english.matches("song.flac").count(), 2);
        assert_eq!(chinese.matches("song.flac").count(), 2);
        assert!(english.contains("200"));
    }
}
