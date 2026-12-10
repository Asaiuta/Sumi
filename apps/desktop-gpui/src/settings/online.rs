use crate::service_config::{Configuration, EditMode, ServiceConfig};
use anyhow::Result;
use sumi_application::application::{
    AppServices,
    online::{NcmScrobbleMode, OnlineSettings as DomainSettings},
};
use sumi_application::stream_quality::QualityPreference;
pub(super) type Values = DomainSettings;
pub(super) type OnlineSettings = ServiceConfig<Values>;
#[derive(Clone)]
pub(crate) enum Change {
    Quality(&'static str),
    Trial(bool),
    Scrobble(bool),
    ScrobbleMode(NcmScrobbleMode),
    Cache(bool),
    CacheBudget(u64),
}
pub(super) fn labels() -> [&'static str; 5] {
    [
        crate::tr!("settings.standard_lq"),
        crate::tr!("settings.higher_sq"),
        crate::tr!("settings.extreme_hq"),
        crate::tr!("settings.lossless"),
        crate::tr!("settings.hi_res"),
    ]
}

impl Configuration for Values {
    type Change = Change;
    const TOPIC: u32 = crate::updates::PROVIDERS;
    const EDIT_MODE: EditMode = EditMode::Draft;
    async fn load(app: &AppServices) -> Result<Self> {
        Ok(app.online().settings()?.result().await?)
    }
    async fn commit(&self, app: &AppServices, change: Change) -> Result<Self> {
        change.save(app).await
    }
    fn apply(&mut self, change: &Change) {
        change.apply(self);
    }
    fn same_field(left: &Change, right: &Change) -> bool {
        std::mem::discriminant(left) == std::mem::discriminant(right)
    }
}

impl Change {
    fn apply(&self, values: &mut Values) {
        match *self {
            Self::Quality(value) => values.default_level = value.into(),
            Self::Trial(value) => values.allow_trial_playback = value,
            Self::Scrobble(value) => values.ncm_scrobble_enabled = value,
            Self::ScrobbleMode(value) => values.ncm_scrobble_mode = value,
            Self::Cache(value) => values.cache_enabled = value,
            Self::CacheBudget(value) => values.cache_max_bytes = value,
        }
    }
    async fn save(self, app: &AppServices) -> Result<Values> {
        Ok(app
            .online()
            .change_settings(move |latest| self.apply(latest))?
            .result()
            .await?)
    }
}

pub(crate) fn playback_quality_menu(app: AppServices) -> crate::menu::Menu {
    let mut menu = crate::menu::Menu::default().label(crate::tr!("settings.online_audio_quality"));
    for (quality, label) in QualityPreference::COMMON.into_iter().zip(labels()) {
        let app = app.clone();
        menu = menu.item(crate::menu::MenuItem::new(label).on_click(move |_, _, cx| {
            let app = app.clone();
            cx.spawn(async move |cx| {
                let result = Change::Quality(quality.ncm().code()).save(&app).await;
                cx.update(|cx| match result {
                    Ok(_) => crate::feedback::show(
                        crate::tf!("settings.quality_saved", quality = label),
                        false,
                        cx,
                    ),
                    Err(error) => crate::feedback::show(crate::i18n::error(&error), true, cx),
                });
            })
            .detach();
        }));
    }
    menu
}
