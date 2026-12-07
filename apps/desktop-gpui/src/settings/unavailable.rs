//! Read-only entries for capabilities without a working desktop control.
use super::*;

struct Group {
    category: Category,
    title: &'static str,
    reason: &'static str,
    status: Status,
    keys: &'static [&'static str],
}

impl Group {
    fn settings(&self) -> impl Iterator<Item = Setting> + '_ {
        self.keys.iter().map(|key| {
            Setting::text(self.category, key, self.reason)
                .with_status(self.status)
                .in_group(self.title)
        })
    }
}

pub(super) fn settings() -> impl Iterator<Item = Setting> {
    GROUPS.iter().flat_map(Group::settings)
}

pub(super) fn row(key: &'static str) -> SettingRow {
    let setting = settings()
        .find(|setting| setting.key == key)
        .unwrap_or_else(|| panic!("missing unavailable setting {key}"));
    SettingRow::standard(setting, div(), div())
}

pub(super) fn section(title: &'static str, view: &SettingsView, cx: &App) -> Section {
    let group = GROUPS
        .iter()
        .find(|group| group.title == title)
        .unwrap_or_else(|| panic!("missing unavailable group {title}"));
    let rows = group
        .settings()
        .map(|setting| SettingRow::standard(setting, div(), div()));
    view.section(group.title, rows, cx)
}

pub(super) fn section_with_keys(
    title: &'static str,
    keys: &[&'static str],
    view: &SettingsView,
    cx: &App,
) -> Section {
    view.section(title, keys.iter().map(|key| row(key)), cx)
}

const GROUPS: &[Group] = &[
    Group {
        category: Category::General,
        title: "settings.group_protocol",
        reason: "settings.requires_protocol",
        status: Status::Unavailable,
        keys: &["settings.option_orpheus_protocol"],
    },
    Group {
        category: Category::Player,
        title: "settings.group_device_policy",
        reason: "settings.requires_device_policy",
        status: Status::Unavailable,
        keys: &[
            "settings.option_remember_device_volume",
            "settings.option_pause_on_device_switch",
        ],
    },
    Group {
        category: Category::Player,
        title: "settings.group_mix",
        reason: "settings.requires_automix",
        status: Status::InDevelopment,
        keys: &[
            "settings.option_automix_components",
            "settings.option_automix_crossfade_fallback",
            "settings.option_transition_preference",
        ],
    },
    Group {
        category: Category::Player,
        title: "settings.scrobble",
        reason: "settings.requires_report",
        status: Status::Unavailable,
        keys: &["settings.option_netease_scrobble_mode"],
    },
    Group {
        category: Category::Lyrics,
        title: "settings.group_sources",
        reason: "settings.requires_sources",
        status: Status::Unavailable,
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
        status: Status::Unavailable,
        keys: &[
            "settings.option_enable_online_ttmllyric",
            "settings.option_amll_db_server",
        ],
    },
    Group {
        category: Category::Lyrics,
        title: "settings.group_lyric_content",
        reason: "settings.requires_lyric_content",
        status: Status::Unavailable,
        keys: &[
            "settings.option_detect_background_lyrics",
            "settings.option_cjk_transform",
        ],
    },
    Group {
        category: Category::Lyrics,
        title: "settings.group_rich",
        reason: "settings.requires_rich",
        status: Status::Unavailable,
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
        status: Status::Unavailable,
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
        status: Status::Unavailable,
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
        status: Status::Unavailable,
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
        status: Status::Unavailable,
        keys: &[
            "settings.option_toggle_island_key",
            "settings.option_toggle_taskbar_key",
        ],
    },
    Group {
        category: Category::Services,
        title: "settings.group_proxy",
        reason: "settings.requires_proxy",
        status: Status::Unavailable,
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
        status: Status::Unavailable,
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
        status: Status::Unavailable,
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
        status: Status::Unavailable,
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
        status: Status::Unavailable,
        keys: &["settings.option_ai_model_config"],
    },
    Group {
        category: Category::MediaSources,
        title: "settings.group_servers",
        reason: "settings.requires_servers",
        status: Status::Unavailable,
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
        status: Status::Unavailable,
        keys: &[
            "settings.option_cache_streaming",
            "settings.option_clear_artist",
            "settings.option_clear_background",
            "settings.option_clear_ttml",
            "settings.option_clear_match",
        ],
    },
    Group {
        category: Category::About,
        title: about::UPDATE_GROUP,
        reason: about::UPDATE_UNAVAILABLE,
        status: Status::Unavailable,
        keys: &[
            "settings.option_update_channel",
            "settings.option_auto_check_update",
        ],
    },
];
