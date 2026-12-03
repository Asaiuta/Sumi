//! Sidebar geometry is data. Only native virtual-list callbacks build row elements.
use super::data::Groups;
use gpui_kit::{Pixels, Size, px, size};
use std::rc::Rc;

pub fn navigation_height(sources: bool, downloads: bool) -> f32 {
    (if sources { 512. } else { 466. }) + if downloads { 46. } else { 0. }
}

#[derive(Clone, Copy)]
pub enum Row {
    Navigation,
    Heading,
    Owned(usize),
    SavedHeading,
    Saved(usize),
    Retry,
    Footer,
}

#[derive(Default)]
pub struct Layout {
    pub rows: Vec<Row>,
    pub sizes: Rc<Vec<Size<Pixels>>>,
    key: Option<(f32, bool, bool, bool)>,
}
impl Layout {
    pub fn invalidate(&mut self) {
        self.key = None;
    }
    pub fn sync(
        &mut self,
        groups: &Groups,
        online: bool,
        error: bool,
        expansion: f32,
        covers: bool,
        navigation: (bool, bool),
    ) {
        let (sources, downloads) = navigation;
        if self.key == Some((expansion, covers, sources, downloads)) {
            return;
        }
        self.key = Some((expansion, covers, sources, downloads));
        self.rows.clear();
        self.rows.extend([Row::Navigation, Row::Heading]);
        self.rows.extend(
            groups
                .owned
                .iter()
                .enumerate()
                .filter(|(_, p)| !online || !p.favorite)
                .map(|(i, _)| Row::Owned(i)),
        );
        if online && !groups.saved.is_empty() {
            self.rows.push(Row::SavedHeading);
            self.rows.extend((0..groups.saved.len()).map(Row::Saved));
        }
        if error {
            self.rows.push(Row::Retry);
        }
        self.rows.push(Row::Footer);
        self.sizes = Rc::new(
            self.rows
                .iter()
                .map(|row| {
                    size(
                        px(0.),
                        px(match row {
                            Row::Navigation => navigation_height(sources, downloads),
                            Row::Heading => 48. * expansion,
                            Row::Owned(_) | Row::Saved(_) => {
                                if covers {
                                    56.
                                } else {
                                    46.
                                }
                            }
                            Row::SavedHeading => 9. + 44. * expansion,
                            Row::Retry => 32.,
                            Row::Footer => 12.,
                        }),
                    )
                })
                .collect(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout_preserves_headers_hidden_favorites_and_collapsed_geometry() {
        let playlist = |playlist_id: &str, name: &str, favorite| crate::playlists::data::Playlist {
            playlist_id: playlist_id.into(),
            name: name.into(),
            track_count: 0,
            cover_media_id: None,
            cover_url: None,
            description: None,
            favorite,
            updated_at_epoch_secs: 0,
        };
        let groups = Groups {
            owned: vec![
                playlist("1", "Favorites", true),
                playlist("2", "Mine", false),
            ],
            saved: vec![playlist("3", "Saved", false)],
        };
        let mut layout = Layout::default();
        layout.sync(&groups, true, true, 1., false, (true, false));
        assert_eq!(layout.rows.len(), 7);
        assert!(matches!(layout.rows[2], Row::Owned(1)));
        assert_eq!(
            layout
                .sizes
                .iter()
                .map(|s| f32::from(s.height))
                .sum::<f32>(),
            749.
        );
        let sizes = layout.sizes.clone();
        layout.sync(&groups, true, true, 1., false, (true, false));
        assert!(Rc::ptr_eq(&sizes, &layout.sizes));
        layout.sync(&groups, true, true, 0., true, (true, false));
        assert_eq!(layout.sizes[1].height, px(0.));
        assert_eq!(layout.sizes[2].height, px(56.));
        assert_eq!(layout.sizes[3].height, px(9.));
        layout.sync(&groups, true, true, 0., true, (false, false));
        assert_eq!(layout.sizes[0].height, px(466.));
        assert_eq!(layout.sizes[2].height, px(56.));
    }
}
