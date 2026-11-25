use super::*;
use crate::assets::Icon;
use crate::remote::{Configuration, Remote};
use crate::{controls::ActionButton, select_field::SelectField};
use sumi_app::application::{
    AppServices,
    downloads::{DownloadSettings, FileName, FolderScheme, LyricFormat, Overwrite, SettingsChange},
};

pub(super) type Download = Remote<DownloadSettings>;

impl Configuration for DownloadSettings {
    type Change = SettingsChange;
    const TOPIC: u16 = crate::updates::SETTINGS;
    async fn load(app: &AppServices) -> anyhow::Result<Self> {
        Ok(app.downloads().settings()?.result().await?)
    }
    async fn commit(&self, app: &AppServices, change: Self::Change) -> anyhow::Result<Self> {
        Ok(app.downloads().change_settings(change)?.result().await?)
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
        let (disabled, values, error, busy) = {
            let model = self.download.read(cx);
            (
                model.disabled() || self.download_picker.is_some(),
                model.value.clone().unwrap_or_default(),
                model.error.clone(),
                model.busy(),
            )
        };
        let mut sections = vec![];
        if let Some(error) = error {
            let retry = self.download.clone();
            sections.push(self.section(
                "settings.downloads",
                [self.lazy_row(
                    "settings.download_settings_could_not_be_updated",
                    error,
                    |_window, _cx| {
                        ActionButton::labeled(
                            "download-settings-retry",
                            crate::tr!("cloud.retry"),
                            32.,
                        )
                        .scaled(self.scale)
                        .disabled(busy)
                        .on_click(move |_, _, cx| retry.update(cx, |m, cx| m.refresh(cx)))
                    },
                    cx,
                    window,
                )],
                cx,
            ));
        }
        let toggle = |id: &'static str,
                      label_key: &'static str,
                      description: &'static str,
                      value: bool,
                      change: fn(bool) -> SettingsChange,
                      window: &mut Window,
                      cx: &mut App| {
            let model = self.download.clone();
            self.lazy_row(
                label_key,
                description,
                |window, cx| {
                    crate::controls::toggle_scaled(
                        id,
                        crate::i18n::text(label_key),
                        value,
                        self.scale,
                        window,
                        cx,
                    )
                    .disabled(disabled)
                    .on_change(move |value, _, _, cx| {
                        model.update(cx, |m, cx| m.change(change(value), cx))
                    })
                },
                cx,
                window,
            )
        };
        let reset = self.download.clone();
        let scale = self.scale;
        let can_reset_directory = values.dir.is_some();
        let pick_directory = cx.listener(|this, _, _, cx| this.pick_download_directory(cx));
        let open_directory = values.resolved_dir.clone().or_else(|| values.dir.clone());
        let directory = open_directory.as_ref().map_or_else(
            || crate::tr!("settings.system_music_folder_sumi").to_string(),
            |p| p.display().to_string(),
        );
        sections.push(self.section(
            "settings.downloads",
            [
                toggle(
                    "download-enabled",
                    "settings.enable_downloads",
                    "",
                    values.enabled,
                    SettingsChange::Enabled,
                    window,
                    cx,
                ),
                self.lazy_row(
                    "settings.download_folder",
                    directory,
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
                                .disabled(disabled || open_directory.is_none())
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
                                .disabled(disabled || !can_reset_directory)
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
                                .disabled(disabled)
                                .on_click(pick_directory),
                            )
                    },
                    cx,
                    window,
                ),
            ],
            cx,
        ));
        let quality = self.download.clone();
        let mut labels: Vec<String> = online::labels().iter().map(|v| (*v).into()).collect();
        let selected = online::LEVELS
            .iter()
            .position(|v| *v == values.quality)
            .unwrap_or_else(|| {
                labels.push(crate::tf!("settings.current_quality", a0 = values.quality));
                labels.len() - 1
            });
        let name = self.download.clone();
        let folder = self.download.clone();
        let overwrite = self.download.clone();
        let lyric = self.download.clone();
        let options = vec![
            self.lazy_row(
                "settings.download_quality",
                crate::tr!(
                    "settings.preferred_quality_for_downloads_actual_availability_depends_on"
                ),
                |_window, _cx| {
                    SelectField::new(
                        "download-quality",
                        crate::tr!("settings.download_quality"),
                        &labels,
                        selected,
                    )
                    .scaled(self.scale)
                    .disabled(disabled)
                    .on_change(move |index, _, cx| {
                        if let Some(level) = online::LEVELS.get(index) {
                            quality.update(cx, |m, cx| {
                                m.change(SettingsChange::Quality((*level).into()), cx)
                            });
                        }
                    })
                },
                cx,
                window,
            ),
            toggle(
                "download-playback-url",
                "settings.simulate_playback_for_download",
                crate::tr!("settings.use_the_playback_link_as_the_audio_source_when_downloading"),
                values.use_playback_url,
                SettingsChange::UsePlaybackUrl,
                window,
                cx,
            ),
            self.lazy_row(
                "settings.filename_format",
                crate::tr!("settings.how_downloaded_files_are_named"),
                |_window, _cx| {
                    SelectField::new(
                        "download-filename",
                        crate::tr!("settings.filename_format"),
                        &[
                            crate::tr!("settings.song_name"),
                            crate::tr!("settings.artist_title"),
                            crate::tr!("settings.title_artist"),
                        ],
                        values.file_name as usize,
                    )
                    .scaled(self.scale)
                    .disabled(disabled)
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
            ),
            self.lazy_row(
                "settings.smart_foldering",
                crate::tr!("settings.organize_downloads_into_subfolders_by_rule"),
                |_window, _cx| {
                    SelectField::new(
                        "download-folders",
                        crate::tr!("settings.smart_foldering"),
                        &[
                            crate::tr!("settings.no_subfolders"),
                            crate::tr!("settings.by_artist"),
                            crate::tr!("settings.by_artist_album"),
                        ],
                        values.folder_scheme as usize,
                    )
                    .scaled(self.scale)
                    .disabled(disabled)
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
            ),
            self.lazy_row(
                "settings.duplicate_handling",
                crate::tr!("settings.what_to_do_when_the_target_file_already_exists"),
                |_window, _cx| {
                    SelectField::new(
                        "download-overwrite",
                        crate::tr!("settings.duplicate_handling"),
                        &[
                            crate::tr!("settings.keep_both_add_number"),
                            crate::tr!("settings.overwrite"),
                            crate::tr!("settings.skip"),
                        ],
                        values.overwrite as usize,
                    )
                    .scaled(self.scale)
                    .disabled(disabled)
                    .on_change(move |index, _, cx| {
                        if let Some(value) =
                            [Overwrite::Rename, Overwrite::Replace, Overwrite::Skip].get(index)
                        {
                            overwrite.update(cx, |m, cx| {
                                m.change(SettingsChange::Overwrite(*value), cx)
                            });
                        }
                    })
                },
                cx,
                window,
            ),
            self.lazy_row(
                "settings.lyric_file_format",
                crate::tr!("settings.format_for_saved_and_embedded_lyrics"),
                |_window, _cx| {
                    SelectField::new(
                        "download-lyric-format",
                        crate::tr!("settings.lyric_file_format"),
                        &[
                            crate::tr!("settings.lrc_line"),
                            crate::tr!("settings.enhanced_lrc_word"),
                        ],
                        values.lyric_format as usize,
                    )
                    .scaled(self.scale)
                    .disabled(disabled)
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
            ),
        ];
        sections.push(self.section("settings.download_options", options, cx));
        let rows = [
            (
                "download-cover",
                "settings.embed_cover",
                crate::tr!("settings.write_the_cover_into_the_downloaded_audio_file"),
                values.embed_cover,
                SettingsChange::EmbedCover as fn(bool) -> SettingsChange,
            ),
            (
                "download-meta",
                "settings.embed_metadata",
                crate::tr!("settings.write_title_artist_and_album_into_file_tags"),
                values.embed_meta,
                SettingsChange::EmbedMeta,
            ),
            (
                "download-lyric",
                "settings.embed_lyrics",
                crate::tr!("settings.write_lyrics_into_file_tags"),
                values.embed_lyric,
                SettingsChange::EmbedLyric,
            ),
            (
                "download-lrc",
                "settings.save_lyric_file",
                crate::tr!("settings.save_an_additional_lyric_file_in_the_same_folder"),
                values.write_lrc,
                SettingsChange::WriteLrc,
            ),
            (
                "download-ttml",
                "settings.also_save_as_ttml",
                crate::tr!(
                    "settings.include_original_lyrics_translation_and_transliteration_in_one"
                ),
                values.save_ttml,
                SettingsChange::SaveTtml,
            ),
        ]
        .into_iter()
        .map(|(id, label, description, value, change)| {
            toggle(id, label, description, value, change, window, cx)
        })
        .collect::<Vec<_>>();
        sections.push(self.section("settings.file_tags_and_lyrics", rows, cx));
        sections
    }
}
