use super::*;
use crate::assets::Icon;
use crate::service_config::{Configuration, EditMode, ServiceConfig};
use crate::{controls::ActionButton, select_field::SelectField};
use sumi_application::application::AppServices;
use sumi_application::download::{
    DownloadSettings, FileName, FolderScheme, LyricFormat, Overwrite, SettingsChange,
};

pub(super) type Download = ServiceConfig<DownloadSettings>;

impl Configuration for DownloadSettings {
    type Change = SettingsChange;
    const TOPIC: u32 = crate::updates::SETTINGS;
    const EDIT_MODE: EditMode = EditMode::Draft;
    async fn load(app: &AppServices) -> anyhow::Result<Self> {
        Ok(app.downloads().settings()?.result().await?)
    }
    async fn commit(&self, app: &AppServices, change: Self::Change) -> anyhow::Result<Self> {
        Ok(app.downloads().change_settings(change)?.result().await?)
    }
    fn apply(&mut self, change: &SettingsChange) {
        change.clone().apply(self);
    }
    fn same_field(left: &SettingsChange, right: &SettingsChange) -> bool {
        std::mem::discriminant(left) == std::mem::discriminant(right)
    }
}

#[cfg(test)]
mod tests {
    use super::{Configuration, DownloadSettings, SettingsChange};

    #[test]
    fn directory_draft_invalidates_the_previous_resolved_path() {
        let mut draft = DownloadSettings {
            dir: Some("D:/old".into()),
            resolved_dir: Some("D:/old".into()),
            ..Default::default()
        };
        Configuration::apply(
            &mut draft,
            &SettingsChange::Directory(Some("D:/new".into())),
        );
        assert_eq!(draft.dir, Some("D:/new".into()));
        assert!(draft.resolved_dir.is_none());

        draft.resolved_dir = Some("D:/new".into());
        Configuration::apply(&mut draft, &SettingsChange::Directory(None));
        assert!(draft.dir.is_none());
        assert!(draft.resolved_dir.is_none());
    }
}

impl SettingsView {
    fn pick_download_directory(&mut self, cx: &mut Context<Self>) {
        if self.download_picker.is_some() || self.download.read(cx).disabled() {
            return;
        }
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(crate::tr!("settings.choose_download_folder").into()),
        });
        self.download_picker = Some(cx.spawn(async move |this, cx| {
            let result = picker.await;
            let _ = this.update(cx, |this, cx| {
                this.download_picker = None;
                match result {
                    Ok(Ok(Some(mut paths))) => {
                        if let Some(path) = paths.pop() {
                            this.download.update(cx, |model, cx| {
                                model.change(SettingsChange::Directory(Some(path)), cx)
                            });
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => crate::feedback::show(
                        crate::i18n::error(&error)
                            .context("settings.could_not_choose_download_folder", "error"),
                        true,
                        cx,
                    ),
                    Err(error) => crate::feedback::show(
                        crate::i18n::error(&error)
                            .context("settings.could_not_choose_download_folder", "error"),
                        true,
                        cx,
                    ),
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn download_settings(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        let model = self.download.read(cx);
        let page = DownloadPage {
            view: self,
            values: model.value().cloned().unwrap_or_default(),
            disabled: model.disabled() || self.download_picker.is_some(),
        };
        let busy = model.busy();
        let mut sections = Vec::with_capacity(4);
        if settings::DOWNLOAD_SETTINGS_COULD_NOT_BE_UPDATED.is_available(self, cx) {
            sections.push(page.error(busy, window, cx));
        }
        sections.push(page.directory(window, cx));
        sections.push(page.options(window, cx));
        sections.push(page.tags(window, cx));
        sections
    }
}

struct DownloadPage<'a> {
    view: &'a SettingsView,
    values: DownloadSettings,
    disabled: bool,
}

impl DownloadPage<'_> {
    fn error(&self, busy: bool, window: &mut Window, cx: &mut App) -> Section {
        let retry = self.view.download.clone();
        self.view.section(
            "settings.downloads",
            [self.view.row(
                settings::DOWNLOAD_SETTINGS_COULD_NOT_BE_UPDATED,
                |_window, _cx| {
                    ActionButton::labeled("download-settings-retry", crate::tr!("cloud.retry"), 32.)
                        .scaled(self.view.scale)
                        .disabled(busy)
                        .on_click(move |_, _, cx| retry.update(cx, |m, cx| m.retry(cx)))
                },
                cx,
                window,
            )],
            cx,
        )
    }

    fn toggle(
        &self,
        text: (&'static str, Setting),
        value: bool,
        change: fn(bool) -> SettingsChange,
        window: &mut Window,
        cx: &mut App,
    ) -> SettingRow {
        let (id, setting) = text;
        let model = self.view.download.clone();
        self.view.row(
            setting,
            |window, cx| {
                crate::controls::toggle_scaled(
                    id,
                    crate::i18n::text(setting.key),
                    value,
                    self.view.scale,
                    window,
                    cx,
                )
                .disabled(self.disabled)
                .on_change(move |value, _, _, cx| {
                    model.update(cx, |m, cx| m.change(change(value), cx))
                })
            },
            cx,
            window,
        )
    }

    fn directory(&self, window: &mut Window, cx: &mut Context<SettingsView>) -> Section {
        let reset = self.view.download.clone();
        let scale = self.view.scale;
        let can_reset_directory = self.values.dir.is_some();
        let pick_directory = cx.listener(|this, _, _, cx| this.pick_download_directory(cx));
        let open_directory = self
            .values
            .resolved_dir
            .clone()
            .or_else(|| self.values.dir.clone());
        self.view.section(
            "settings.downloads",
            [
                self.toggle(
                    ("download-enabled", settings::ENABLE_DOWNLOADS),
                    self.values.enabled,
                    SettingsChange::Enabled,
                    window,
                    cx,
                ),
                self.view.row(
                    settings::DOWNLOAD_FOLDER,
                    move |_window, _cx| {
                        div()
                            .flex()
                            .gap(px(8. * scale))
                            .child(
                                ActionButton::labeled(
                                    "download-directory-open",
                                    crate::tr!("settings.open"),
                                    32.,
                                )
                                .icon(Icon::FolderOpen)
                                .scaled(scale)
                                .disabled(self.disabled || open_directory.is_none())
                                .on_click(move |_, _, cx| {
                                    if let Some(path) = &open_directory {
                                        cx.reveal_path(path);
                                    }
                                }),
                            )
                            .child(
                                ActionButton::labeled(
                                    "download-directory-reset",
                                    crate::tr!("assets.reset"),
                                    32.,
                                )
                                .scaled(scale)
                                .disabled(self.disabled || !can_reset_directory)
                                .on_click(move |_, _, cx| {
                                    reset.update(cx, |m, cx| {
                                        m.change(SettingsChange::Directory(None), cx)
                                    })
                                }),
                            )
                            .child(
                                ActionButton::labeled(
                                    "download-directory",
                                    crate::tr!("settings.change_765"),
                                    32.,
                                )
                                .scaled(scale)
                                .disabled(self.disabled)
                                .on_click(pick_directory),
                            )
                    },
                    cx,
                    window,
                ),
            ],
            cx,
        )
    }

    fn options(&self, window: &mut Window, cx: &mut App) -> Section {
        let rows = vec![
            self.quality(window, cx),
            self.toggle(
                (
                    "download-playback-url",
                    settings::SIMULATE_PLAYBACK_FOR_DOWNLOAD,
                ),
                self.values.use_playback_url,
                SettingsChange::UsePlaybackUrl,
                window,
                cx,
            ),
            self.filename(window, cx),
            self.folders(window, cx),
            self.overwrite(window, cx),
        ];
        self.view.section("settings.download_options", rows, cx)
    }

    fn quality(&self, window: &mut Window, cx: &mut App) -> SettingRow {
        let quality = self.view.download.clone();
        let mut labels: Vec<String> = online::labels().iter().map(|v| (*v).into()).collect();
        let selected = sumi_application::stream_quality::QualityPreference::COMMON
            .iter()
            .position(|v| *v == self.values.quality)
            .unwrap_or_else(|| {
                labels.push(crate::tf!(
                    "settings.current_quality",
                    a0 = crate::downloads::preference_label(self.values.quality)
                ));
                labels.len() - 1
            });
        self.view.row(
            settings::DOWNLOAD_QUALITY,
            |_window, _cx| {
                SelectField::new(
                    "download-quality",
                    crate::i18n::text(settings::DOWNLOAD_QUALITY.key),
                    &labels,
                    selected,
                )
                .scaled(self.view.scale)
                .disabled(self.disabled)
                .on_change(move |index, _, cx| {
                    if let Some(level) =
                        sumi_application::stream_quality::QualityPreference::COMMON.get(index)
                    {
                        quality.update(cx, |m, cx| m.change(SettingsChange::Quality(*level), cx));
                    }
                })
            },
            cx,
            window,
        )
    }

    fn filename(&self, window: &mut Window, cx: &mut App) -> SettingRow {
        let name = self.view.download.clone();
        self.view.row(
            settings::FILENAME_FORMAT,
            |_window, _cx| {
                SelectField::new(
                    "download-filename",
                    crate::i18n::text(settings::FILENAME_FORMAT.key),
                    &[
                        crate::tr!("settings.song_name"),
                        crate::tr!("settings.artist_title"),
                        crate::tr!("settings.title_artist"),
                    ],
                    self.values.file_name as usize,
                )
                .scaled(self.view.scale)
                .disabled(self.disabled)
                .on_change(move |index, _, cx| {
                    if let Some(value) = [
                        FileName::Title,
                        FileName::ArtistTitle,
                        FileName::TitleArtist,
                    ]
                    .get(index)
                    {
                        name.update(cx, |m, cx| m.change(SettingsChange::FileName(*value), cx));
                    }
                })
            },
            cx,
            window,
        )
    }

    fn folders(&self, window: &mut Window, cx: &mut App) -> SettingRow {
        let folder = self.view.download.clone();
        self.view.row(
            settings::SMART_FOLDERING,
            |_window, _cx| {
                SelectField::new(
                    "download-folders",
                    crate::i18n::text(settings::SMART_FOLDERING.key),
                    &[
                        crate::tr!("settings.no_subfolders"),
                        crate::tr!("settings.by_artist"),
                        crate::tr!("settings.by_artist_album"),
                    ],
                    self.values.folder_scheme as usize,
                )
                .scaled(self.view.scale)
                .disabled(self.disabled)
                .on_change(move |index, _, cx| {
                    if let Some(value) = [
                        FolderScheme::Flat,
                        FolderScheme::Artist,
                        FolderScheme::ArtistAlbum,
                    ]
                    .get(index)
                    {
                        folder.update(cx, |m, cx| {
                            m.change(SettingsChange::FolderScheme(*value), cx)
                        });
                    }
                })
            },
            cx,
            window,
        )
    }

    fn overwrite(&self, window: &mut Window, cx: &mut App) -> SettingRow {
        let overwrite = self.view.download.clone();
        self.view.row(
            settings::DUPLICATE_HANDLING,
            |_window, _cx| {
                SelectField::new(
                    "download-overwrite",
                    crate::i18n::text(settings::DUPLICATE_HANDLING.key),
                    &[
                        crate::tr!("settings.keep_both_add_number"),
                        crate::tr!("settings.overwrite"),
                        crate::tr!("settings.skip"),
                    ],
                    self.values.overwrite as usize,
                )
                .scaled(self.view.scale)
                .disabled(self.disabled)
                .on_change(move |index, _, cx| {
                    if let Some(value) =
                        [Overwrite::Rename, Overwrite::Replace, Overwrite::Skip].get(index)
                    {
                        overwrite
                            .update(cx, |m, cx| m.change(SettingsChange::Overwrite(*value), cx));
                    }
                })
            },
            cx,
            window,
        )
    }

    fn lyric_format(&self, window: &mut Window, cx: &mut App) -> SettingRow {
        let lyric = self.view.download.clone();
        self.view.row(
            settings::LYRIC_FILE_FORMAT,
            |_window, _cx| {
                SelectField::new(
                    "download-lyric-format",
                    crate::i18n::text(settings::LYRIC_FILE_FORMAT.key),
                    &[
                        crate::tr!("settings.lrc_line"),
                        crate::tr!("settings.enhanced_lrc_word"),
                    ],
                    self.values.lyric_format as usize,
                )
                .scaled(self.view.scale)
                .disabled(self.disabled)
                .on_change(move |index, _, cx| {
                    if let Some(value) = [LyricFormat::Line, LyricFormat::Word].get(index) {
                        lyric.update(cx, |m, cx| {
                            m.change(SettingsChange::LyricFormat(*value), cx)
                        });
                    }
                })
            },
            cx,
            window,
        )
    }

    fn tags(&self, window: &mut Window, cx: &mut App) -> Section {
        let mut rows = vec![self.lyric_format(window, cx)];
        rows.extend(
            [
                (
                    "download-cover",
                    settings::EMBED_COVER,
                    self.values.embed_cover,
                    SettingsChange::EmbedCover as fn(bool) -> SettingsChange,
                ),
                (
                    "download-meta",
                    settings::EMBED_METADATA,
                    self.values.embed_meta,
                    SettingsChange::EmbedMeta,
                ),
                (
                    "download-lyric",
                    settings::EMBED_LYRICS,
                    self.values.embed_lyric,
                    SettingsChange::EmbedLyric,
                ),
                (
                    "download-lrc",
                    settings::SAVE_LYRIC_FILE,
                    self.values.write_lrc,
                    SettingsChange::WriteLrc,
                ),
                (
                    "download-ttml",
                    settings::ALSO_SAVE_AS_TTML,
                    self.values.save_ttml,
                    SettingsChange::SaveTtml,
                ),
            ]
            .into_iter()
            .map(|(id, setting, value, change)| {
                self.toggle((id, setting), value, change, window, cx)
            }),
        );
        self.view.section("settings.file_tags_and_lyrics", rows, cx)
    }
}

describe_settings! {
    DOWNLOAD_SETTINGS_COULD_NOT_BE_UPDATED = Setting::dynamic(
        Category::Downloads,
        "settings.download_settings_could_not_be_updated",
        download_error,
    ).when(download_failed);
    ENABLE_DOWNLOADS = Setting::text(
        Category::Downloads,
        "settings.enable_downloads",
        "",
    );
    DOWNLOAD_FOLDER = Setting::dynamic(
        Category::Downloads,
        "settings.download_folder",
        download_directory,
    );
    DOWNLOAD_QUALITY = Setting::text(
        Category::Downloads,
        "settings.download_quality",
        "settings.preferred_quality_for_downloads_actual_availability_depends_on",
    );
    SIMULATE_PLAYBACK_FOR_DOWNLOAD = Setting::text(
        Category::Downloads,
        "settings.simulate_playback_for_download",
        "settings.use_the_playback_link_as_the_audio_source_when_downloading",
    );
    FILENAME_FORMAT = Setting::text(
        Category::Downloads,
        "settings.filename_format",
        "settings.how_downloaded_files_are_named",
    );
    SMART_FOLDERING = Setting::text(
        Category::Downloads,
        "settings.smart_foldering",
        "settings.organize_downloads_into_subfolders_by_rule",
    );
    DUPLICATE_HANDLING = Setting::text(
        Category::Downloads,
        "settings.duplicate_handling",
        "settings.what_to_do_when_the_target_file_already_exists",
    );
    LYRIC_FILE_FORMAT = Setting::text(
        Category::Downloads,
        "settings.lyric_file_format",
        "settings.format_for_saved_and_embedded_lyrics",
    );
    EMBED_COVER = Setting::text(
        Category::Downloads,
        "settings.embed_cover",
        "settings.write_the_cover_into_the_downloaded_audio_file",
    );
    EMBED_METADATA = Setting::text(
        Category::Downloads,
        "settings.embed_metadata",
        "settings.write_title_artist_and_album_into_file_tags",
    );
    EMBED_LYRICS = Setting::text(
        Category::Downloads,
        "settings.embed_lyrics",
        "settings.write_lyrics_into_file_tags",
    );
    SAVE_LYRIC_FILE = Setting::text(
        Category::Downloads,
        "settings.save_lyric_file",
        "settings.save_an_additional_lyric_file_in_the_same_folder",
    );
    ALSO_SAVE_AS_TTML = Setting::text(
        Category::Downloads,
        "settings.also_save_as_ttml",
        "settings.include_original_lyrics_translation_and_transliteration_in_one",
    );
}

fn download_failed(view: &SettingsView, cx: &App) -> bool {
    view.download.read(cx).error().is_some()
}
fn download_error(view: &SettingsView, cx: &App) -> SharedString {
    view.download
        .read(cx)
        .error()
        .map(ToString::to_string)
        .unwrap_or_default()
        .into()
}
fn download_directory(view: &SettingsView, cx: &App) -> SharedString {
    let model = view.download.read(cx);
    model
        .value()
        .and_then(|value| value.resolved_dir.as_ref().or(value.dir.as_ref()))
        .map_or_else(
            || crate::tr!("settings.system_music_folder_sumi").into(),
            |path| path.display().to_string().into(),
        )
}
