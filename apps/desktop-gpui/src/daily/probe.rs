//! Native measurement adapter. Excluded from ordinary builds.
use super::*;

pub(crate) fn seed(view: &mut DailyView, artwork_key: String, cx: &mut Context<DailyView>) {
    let first = crate::native_probe::fixtures::track(artwork_key);
    let mut second = first.clone();
    second.id = sumi_application::TrackId::Ncm(424243);
    second.title = "Second offline track".into();
    let today = chrono::Local::now().date_naive().to_string();
    view.identity.user_id = Some(7);
    view.lane.invalidate();
    view.loading = false;
    view.error = None;
    view.data = Some(Arc::new(DailyRecommendations {
        day: today.clone(),
        today,
        days: vec![],
        tracks: vec![first, second],
    }));
    view.sync_current_row();
    view.notify_heading(cx);
}

impl crate::native_probe::Content for DailyView {
    fn content(&self, _: &gpui_kit::App) -> (bool, bool, bool) {
        let view = self;
        (
            view.loading,
            view.error.is_some(),
            view.data
                .as_ref()
                .is_some_and(|data| !data.tracks.is_empty()),
        )
    }
}
