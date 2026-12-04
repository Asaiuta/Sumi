//! Read-only entries for capabilities without a working desktop control.
use super::*;

struct Group {
    category: Category,
    title: &'static str,
    reason: &'static str,
    keys: &'static [&'static str],
}

impl Group {
    fn settings(&self) -> impl Iterator<Item = Setting> + '_ {
        self.keys.iter().map(|key| {
            Setting::text(self.category, key, self.reason)
                .with_status(Status::Unavailable { group: self.title })
        })
    }
}

pub(super) fn settings() -> impl Iterator<Item = Setting> {
    GROUPS.iter().flat_map(Group::settings)
}

pub(super) fn row(key: &'static str, view: &SettingsView, cx: &App) -> SettingRow {
    let setting = settings()
        .find(|setting| setting.key == key)
        .unwrap_or_else(|| panic!("missing unavailable setting {key}"));
    view.render_row(setting, div(), div(), cx)
}

pub(super) fn section(title: &'static str, view: &SettingsView, cx: &App) -> Section {
    let group = GROUPS
        .iter()
        .find(|group| group.title == title)
        .unwrap_or_else(|| panic!("missing unavailable group {title}"));
    let rows = group
        .settings()
        .map(|setting| view.render_row(setting, div(), div(), cx));
    let mut section = view.section(group.title, rows, cx);
    section.note = Some(group.reason);
    section
}

pub(super) fn section_with_keys(
    title: &'static str,
    reason: &'static str,
    keys: &[&'static str],
    view: &SettingsView,
    cx: &App,
) -> Section {
    let rows = keys.iter().map(|key| row(key, view, cx));
    let mut section = view.section(title, rows, cx);
    section.note = Some(reason);
    section
}

const GROUPS: &[Group] = &[
    Group {
        category: Category::General,
        title: "settings.group_protocol",
        reason: "settings.requires_protocol",
        keys: &["settings.option_orpheus_protocol"],
    },
    Group {
        category: Category::General,
        title: "settings.group_perf",
        reason: "settings.requires_perf",
        keys: &["settings.option_show_performance_monitor"],
    },
    Group {
        category: Category::Appearance,
        title: "settings.group_wallpaper",
        reason: "settings.requires_wallpaper",
        keys: &[
            "settings.option_appearance_style",
            "settings.option_background_image",
            "settings.option_background_blur",
            "settings.option_background_dim",
            "settings.option_background_scale",
        ],
    },
    Group {
        category: Category::Appearance,
        title: "settings.group_navigation",
        reason: "settings.requires_navigation",
        keys: &["settings.option_layout_mode"],
    },
    Group {
        category: Category::Appearance,
        title: "settings.group_motion",
        reason: "settings.requires_motion",
        keys: &[
            "settings.option_route_slide",
            "settings.option_route_zoom",
            "settings.option_seamless_transition",
        ],
    },
    Group {
        category: Category::Appearance,
        title: "settings.group_player_layout",
        reason: "settings.requires_player_layout",
        keys: &["settings.option_playback_source_link"],
    },
    Group {
        category: Category::Appearance,
        title: "settings.group_artwork_motion",
        reason: "settings.requires_artwork_motion",
        keys: &[
            #[cfg(not(windows))]
            "settings.option_motion_cover",
            "settings.option_player_bg_renderer",
            "settings.option_player_bg_flow_speed",
            "settings.option_player_bg_render_scale",
            "settings.option_player_bg_fps",
            "settings.option_player_bg_freeze_on_pause",
            "settings.option_player_bg_beat",
            "settings.option_animated_background",
        ],
    },
    Group {
        category: Category::Player,
        title: "settings.group_transport",
        reason: "settings.requires_transport",
        keys: &[
            "settings.option_auto_play",
            "settings.option_remember_last_track",
            "settings.option_fade_enabled",
            "settings.option_fade_duration",
        ],
    },
    Group {
        category: Category::Player,
        title: "settings.group_device_policy",
        reason: "settings.requires_device_policy",
        keys: &[
            "settings.option_remember_device_volume",
            "settings.option_pause_on_device_switch",
        ],
    },
    Group {
        category: Category::Player,
        title: "settings.group_mix",
        reason: "settings.requires_mix",
        keys: &[
            "settings.option_transition_mode",
            "settings.option_automix_components",
            "settings.option_automix_crossfade_fallback",
            "settings.option_transition_preference",
        ],
    },
    Group {
        category: Category::Player,
        title: "settings.group_report",
        reason: "settings.requires_report",
        keys: &["settings.option_netease_scrobble_mode"],
    },
    Group {
        category: Category::Lyrics,
        title: "settings.group_sources",
        reason: "settings.requires_sources",
        keys: &[
            "settings.option_lyric_source_preference",
            "settings.option_smart_prefer_online",
            "settings.option_prefer_plugin_lyric",
            "settings.option_lyric_source_order",
            "settings.option_lyric_format_order",
        ],
    },
    Group {
        category: Category::Lyrics,
        title: "settings.group_ttml",
        reason: "settings.requires_ttml",
        keys: &[
            "settings.option_enable_online_ttmllyric",
            "settings.option_amll_db_server",
        ],
    },
    Group {
        category: Category::Lyrics,
        title: "settings.group_lyric_content",
        reason: "settings.requires_lyric_content",
        keys: &[
            "settings.option_detect_background_lyrics",
            "settings.option_cjk_transform",
            "settings.option_enable_exclude_lyrics",
            "settings.option_exclude_lyrics_rules",
        ],
    },
    Group {
        category: Category::Lyrics,
        title: "settings.group_rich",
        reason: "settings.requires_rich",
        keys: &[
            "settings.option_show_ruby",
            "settings.option_show_word_romanization",
            "settings.option_auto_lyric_align",
            "settings.option_bg_always_below",
        ],
    },
    Group {
        category: Category::Lyrics,
        title: "settings.group_effects",
        reason: "settings.requires_effects",
        keys: &[
            "settings.option_lyric_blend_mode",
            "settings.option_enable_balanced_wrap",
            "settings.option_enable_float_animation",
            "settings.option_enable_emphasize_effect",
            "settings.option_enable_blur",
        ],
    },
    Group {
        category: Category::ExternalLyrics,
        title: "settings.group_island",
        reason: "settings.requires_island",
        keys: &[
            "settings.option_dynamic_island_enabled",
            "settings.option_dynamic_island_scale",
            "settings.option_dynamic_island_font_weight",
            "settings.option_dynamic_island_word_by_word",
            "settings.option_dynamic_island_transition",
            "settings.option_dynamic_island_double_line",
            "settings.option_dynamic_island_show_translation",
            "settings.option_dynamic_island_played_color",
            "settings.option_dynamic_island_unplayed_color",
            "settings.option_dynamic_island_background_color",
            "settings.option_dynamic_island_always_on_top",
            "settings.option_dynamic_island_snap_centered",
            "settings.option_dynamic_island_non_occlusive",
            "settings.option_island_font",
        ],
    },
    Group {
        category: Category::ExternalLyrics,
        title: "settings.group_taskbar",
        reason: "settings.requires_taskbar",
        keys: &[
            "settings.option_taskbar_lyric_enabled",
            "settings.option_taskbar_lyric_position",
            "settings.option_taskbar_lyric_auto_max_width",
            "settings.option_taskbar_lyric_auto_adjust_occupied_space",
            "settings.option_taskbar_lyric_max_width",
            "settings.option_taskbar_lyric_left_margin",
            "settings.option_taskbar_lyric_right_margin",
            "settings.option_taskbar_lyric_color_mode",
            "settings.option_taskbar_lyric_show_background",
            "settings.option_taskbar_lyric_font_size",
            "settings.option_taskbar_lyric_font_weight",
            "settings.option_taskbar_lyric_show_cover",
            "settings.option_taskbar_lyric_word_by_word",
            "settings.option_taskbar_lyric_double_line",
            "settings.option_taskbar_lyric_show_translation",
            "settings.option_taskbar_font",
        ],
    },
    Group {
        category: Category::Hotkeys,
        title: "settings.group_extra_shortcuts",
        reason: "settings.requires_extra_shortcuts",
        keys: &[
            "settings.option_toggle_island_key",
            "settings.option_toggle_taskbar_key",
        ],
    },
    Group {
        category: Category::Services,
        title: "settings.group_proxy",
        reason: "settings.requires_proxy",
        keys: &[
            "settings.option_network_proxy_protocol",
            "settings.option_network_proxy_host",
            "settings.option_network_proxy_port",
            "settings.option_network_proxy_test",
            "settings.option_netease_real_ip",
        ],
    },
    Group {
        category: Category::Services,
        title: "settings.group_presence",
        reason: "settings.requires_presence",
        keys: &[
            "settings.option_discord_enabled",
            "settings.option_discord_show_when_paused",
            "settings.option_discord_display_mode",
        ],
    },
    Group {
        category: Category::Services,
        title: "settings.group_lastfm",
        reason: "settings.requires_lastfm",
        keys: &[
            "settings.option_lastfm_enabled",
            "settings.option_lastfm_account",
            "settings.option_lastfm_scrobble",
            "settings.option_lastfm_now_playing",
            "settings.option_lastfm_love_sync",
        ],
    },
    Group {
        category: Category::Services,
        title: "settings.group_remote",
        reason: "settings.requires_remote",
        keys: &[
            "settings.option_external_api_enabled",
            "settings.option_external_api_ws",
            "settings.option_external_api_allow_lan",
            "settings.option_external_api_port",
        ],
    },
    Group {
        category: Category::AiIntegration,
        title: "settings.group_models",
        reason: "settings.requires_models",
        keys: &["settings.option_ai_model_config"],
    },
    Group {
        category: Category::MediaSources,
        title: "settings.group_servers",
        reason: "settings.requires_servers",
        keys: &[
            "settings.option_subsonic_servers",
            "settings.option_jellyfin_servers",
            "settings.option_emby_servers",
        ],
    },
    Group {
        category: Category::LocalCache,
        title: "settings.group_server_cache",
        reason: "settings.requires_server_cache",
        keys: &[
            "settings.option_cache_streaming",
            "settings.option_motion_cover_size_limit",
            "settings.option_clear_motion_cover",
            "settings.option_clear_artist",
            "settings.option_clear_background",
            "settings.option_clear_ttml",
            "settings.option_clear_match",
        ],
    },
    Group {
        category: Category::About,
        title: "settings.group_updates",
        reason: "settings.requires_updates",
        keys: &[
            "settings.option_check_update_now",
            "settings.option_update_channel",
            "settings.option_auto_check_update",
        ],
    },
];
