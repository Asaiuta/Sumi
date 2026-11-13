use anyhow::Result;
use chrono::{Datelike, NaiveDate};
use lyne_app::application::AppServices;
use serde::Deserialize;

#[derive(Default, Deserialize)]
pub struct Activity {
    pub today: String,
    pub daily: Vec<Day>,
    pub hourly: Vec<Hour>,
    pub albums: Vec<Group>,
    pub artists: Vec<Group>,
}
#[derive(Deserialize)]
pub struct Day {
    pub day: String,
    pub play_count: u64,
}
#[derive(Deserialize)]
pub struct Hour {
    pub hour: usize,
    pub play_count: u64,
}
#[derive(Deserialize)]
pub struct Group {
    pub name: String,
    pub artist: Option<String>,
    pub media_id: String,
    pub play_count: u64,
    pub local: bool,
}
#[derive(Deserialize)]
pub struct Song {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub media_id: String,
    pub source_path: String,
    pub ncm_song_id: Option<u64>,
    pub play_count: u64,
}
pub async fn load(app: &AppServices) -> Result<(Activity, Vec<Song>)> {
    let activity = app.library().listening_activity()?.result().await?;
    let songs = app.library().top_tracks(10)?.result().await?;
    let groups = |items: Vec<lyne_app::app_database::ListeningGroup>| {
        items
            .into_iter()
            .map(|g| Group {
                name: g.name,
                artist: g.artist,
                media_id: g.media_id,
                play_count: g.play_count,
                local: g.local,
            })
            .collect()
    };
    Ok((
        Activity {
            today: activity.today,
            daily: activity
                .daily
                .into_iter()
                .map(|d| Day {
                    day: d.day,
                    play_count: d.play_count,
                })
                .collect(),
            hourly: activity
                .hourly
                .into_iter()
                .map(|h| Hour {
                    hour: h.hour as usize,
                    play_count: h.play_count,
                })
                .collect(),
            albums: groups(activity.albums),
            artists: groups(activity.artists),
        },
        songs
            .into_iter()
            .map(|t| Song {
                title: t.title,
                artist: t.artist,
                media_id: t.media_id,
                source_path: t.source_path,
                ncm_song_id: t.ncm_song_id.and_then(|id| u64::try_from(id).ok()),
                play_count: t.play_count,
            })
            .collect(),
    ))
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
