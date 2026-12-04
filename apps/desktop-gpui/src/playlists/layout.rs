//! Sidebar geometry is data. Only native virtual-list callbacks build row elements.
use super::data::Groups;
use crate::sidebar_preferences::{
    MY_PLAYLISTS_KEY, SUBSCRIBED_PLAYLISTS_KEY, SidebarPreferences, navigation_height as height_of,
    ordered_indices,
};
use gpui_kit::{Pixels, Size, px, size};
use std::rc::Rc;

pub fn navigation_height(
    sources: bool,
    downloads: bool,
    expansion: f32,
    sidebar: &SidebarPreferences,
) -> f32 {
    let sections = sidebar.navigation_sections(sources, downloads);
    height_of(&sections, expansion)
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
    key: Option<(f32, bool, bool, bool, bool, SidebarPreferences)>,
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
        sidebar: &SidebarPreferences,
    ) {
        let (sources, downloads) = navigation;
        let key = (
            expansion,
            covers,
            online,
            sources,
            downloads,
            sidebar.clone(),
        );
        if self.key == Some(key.clone()) {
            return;
        }
        self.key = Some(key);
        self.rows.clear();
        self.rows.push(Row::Navigation);
        if !sidebar.hidden_keys.contains(MY_PLAYLISTS_KEY) {
            self.rows.push(Row::Heading);
            let visible: Vec<_> = groups
                .owned
                .iter()
                .enumerate()
                .filter(|(_, playlist)| !online || !playlist.favorite)
                .filter(|(_, playlist)| {
                    !sidebar
                        .hidden_keys
                        .contains(&playlist_route_key(&playlist.playlist_id, online))
                })
                .map(|(index, playlist)| (index, playlist_route_key(&playlist.playlist_id, online)))
                .collect();
            let keys: Vec<_> = visible.iter().map(|(_, key)| key.clone()).collect();
            self.rows.extend(
                ordered_indices(&keys, sidebar.playlist_order(online, false))
                    .into_iter()
                    .map(|index| Row::Owned(visible[index].0)),
            );
        }
        if online
            && !sidebar.hidden_keys.contains(SUBSCRIBED_PLAYLISTS_KEY)
            && !groups.saved.is_empty()
        {
            let visible: Vec<_> = groups
                .saved
                .iter()
                .enumerate()
                .filter(|(_, playlist)| {
                    !sidebar
                        .hidden_keys
                        .contains(&playlist_route_key(&playlist.playlist_id, true))
                })
                .map(|(index, playlist)| (index, playlist_route_key(&playlist.playlist_id, true)))
                .collect();
            if !visible.is_empty() {
                self.rows.push(Row::SavedHeading);
                let keys: Vec<_> = visible.iter().map(|(_, key)| key.clone()).collect();
                self.rows.extend(
                    ordered_indices(&keys, sidebar.playlist_order(true, true))
                        .into_iter()
                        .map(|index| Row::Saved(visible[index].0)),
                );
            }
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
                            Row::Navigation => {
                                navigation_height(sources, downloads, expansion, sidebar)
                            }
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

fn playlist_route_key(id: &str, online: bool) -> String {
    if online {
        id.parse::<u64>()
            .map(|id| crate::navigation::PlaylistKey::Online(id).route_key())
            .unwrap_or_default()
    } else {
        crate::navigation::PlaylistKey::Local(id.to_owned()).route_key()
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
        let sidebar = SidebarPreferences::default();
        layout.sync(&groups, true, true, 1., false, (true, false), &sidebar);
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
        layout.sync(&groups, true, true, 1., false, (true, false), &sidebar);
        assert!(Rc::ptr_eq(&sizes, &layout.sizes));
        layout.sync(&groups, true, true, 0., true, (true, false), &sidebar);
        assert_eq!(layout.sizes[1].height, px(0.));
        assert_eq!(layout.sizes[2].height, px(56.));
        assert_eq!(layout.sizes[3].height, px(9.));
        layout.sync(&groups, true, true, 0., true, (false, false), &sidebar);
        assert_eq!(layout.sizes[0].height, px(466.));
        assert_eq!(layout.sizes[2].height, px(56.));
    }
}
