use anyhow::Result;
use chrono::{Datelike, NaiveDate};
use std::collections::HashMap;
use sumi_application::app_database::{ListeningActivity, ListeningDay, ListeningTopTrack};
use sumi_application::application::AppServices;

pub struct Snapshot {
    pub activity: ListeningActivity,
    pub top_tracks: Vec<ListeningTopTrack>,
    pub daily_counts: HashMap<NaiveDate, u64>,
}

pub async fn load(app: &AppServices) -> Result<Snapshot> {
    let activity = app.library().listening_activity()?.result().await?;
    let top_tracks = app.library().top_tracks(10)?.result().await?;
    let daily_counts = daily_counts(&activity.daily);
    Ok(Snapshot {
        activity,
        top_tracks,
        daily_counts,
    })
}

fn daily_counts(days: &[ListeningDay]) -> HashMap<NaiveDate, u64> {
    let mut counts = HashMap::with_capacity(days.len());
    for day in days {
        if let Ok(date) = day.day.parse() {
            counts.entry(date).or_insert(day.play_count);
        }
    }
    counts
}

/// Calendar cells are column-major, Sunday first, with a partial final week.
pub fn calendar(today: NaiveDate) -> Vec<Option<NaiveDate>> {
    let start = today - chrono::Duration::days(89);
    let leading = start.weekday().num_days_from_sunday() as usize;
    (0..leading + 90)
        .map(|i| (i >= leading).then(|| start + chrono::Duration::days((i - leading) as i64)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_counts_index_service_dates_once_and_ignore_invalid_dates() {
        let counts = daily_counts(&[
            ListeningDay {
                day: "2026-11-09".into(),
                play_count: 3,
            },
            ListeningDay {
                day: "invalid".into(),
                play_count: 9,
            },
        ]);

        assert_eq!(counts.get(&"2026-11-09".parse().unwrap()), Some(&3));
        assert_eq!(counts.len(), 1);
    }

    #[test]
    fn calendar_includes_exactly_ninety_dates_across_year_and_leap_day() {
        for date in ["2026-01-03", "2024-03-01", "2026-11-09"] {
            let today = date.parse::<NaiveDate>().unwrap();
            let cells = calendar(today);
            assert_eq!(cells.iter().flatten().count(), 90);
            assert_eq!(cells.last(), Some(&Some(today)));
            for (i, day) in cells
                .iter()
                .enumerate()
                .filter_map(|(i, d)| d.map(|d| (i, d)))
            {
                assert_eq!(i % 7, day.weekday().num_days_from_sunday() as usize);
            }
        }
    }
}
