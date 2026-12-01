use crate::service_config::{Configuration, ServiceConfig};
use anyhow::Result;
use sumi_application::application::{AppServices, online::OnlineSettings as DomainSettings};
pub(super) type Values = DomainSettings;
pub(super) type OnlineSettings = ServiceConfig<Values>;
pub(crate) enum Change {
    Quality(&'static str),
    Trial(bool),
    Cache(bool),
    CacheBudget(u64),
}
pub(super) const LEVELS: [&str; 5] = ["standard", "higher", "exhigh", "lossless", "hires"];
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
    const TOPIC: u16 = crate::updates::PROVIDERS;
    async fn load(app: &AppServices) -> Result<Self> {
        Ok(app.online().settings()?.result().await?)
    }
    async fn commit(&self, app: &AppServices, change: Change) -> Result<Self> {
        let mut latest = Self::load(app).await?;
        match change {
            Change::Quality(v) => latest.default_level = v.into(),
            Change::Trial(v) => latest.allow_trial_playback = v,
            Change::Cache(v) => latest.cache_enabled = v,
            Change::CacheBudget(v) => latest.cache_max_bytes = v,
        }
        Ok(app.online().save_settings(latest)?.result().await?)
    }
}
