use super::*;
use crate::{
    assets::{Icon, icon},
    controls::{ActionButton, tint},
    menu::{ContextMenuExt, MenuItem},
    typography::label,
};
use gpui_kit::prelude::FluentBuilder;
use sumi_application::application::queue::QueueAction;

impl DailyView {
    fn row_menu(
        mut menu: crate::menu::Menu,
        owner: WeakEntity<Self>,
        snapshot: DailySnapshot,
        row: usize,
        entry: sumi_application::application::catalog::CatalogTrack,
        cx: &App,
    ) -> crate::menu::Menu {
        let title = entry.title.clone();
        let artist = entry.artist_names();
        let track_id = entry.id;
        for (label, action) in [
            (crate::tr!("daily.play_now"), QueueAction::Play(row)),
            (crate::tr!("daily.play_next"), QueueAction::Next),
            (crate::tr!("daily.add_to_queue"), QueueAction::Append),
        ] {
            let owner = owner.clone();
            let snapshot = snapshot.clone();
            menu = menu.item(MenuItem::new(label).on_click(move |_, _, cx| {
                let _ = owner.update(cx, |this, cx| {
                    if !snapshot.is_current(this) {
                        return;
                    }
                    match action {
                        QueueAction::Play(_) => this.play(action, false, cx),
                        _ => {
                            if let Some(track) = this
                                .data
                                .as_ref()
                                .and_then(|data| data.tracks.get(row))
                                .cloned()
                            {
                                this.submit(vec![track], action, cx);
                            }
                        }
                    }
                });
            }));
        }

        let download_owner = owner.clone();
        let download_snapshot = snapshot.clone();
        menu = crate::downloads::menu_with(menu, &entry, cx, move |track, quality, cx| {
            let _ = download_owner.update(cx, |this, cx| {
                if download_snapshot.is_current(this) {
                    crate::downloads::enqueue(vec![track], quality, cx);
                }
            });
        });

        let context = crate::track_menu::Context {
            title: title.clone(),
            track_id: Some(track_id),
            can_add: true,
            player_actions: true,
            local_actions: false,
            local_path: None,
            copy_source: crate::downloads::has_completed_download(track_id, cx)
                .then_some(crate::file_clipboard::Source::Downloaded(track_id)),
            media_id: None,
            copy_label: crate::tr!("daily.copy_track_title"),
        };
        crate::track_menu::build(menu.separator(), context, move |action, window, cx| {
            let _ = owner.update(cx, |this, cx| {
                if !snapshot.is_current(this) {
                    return;
                }
                match action {
                    crate::track_menu::Action::AddToPlaylist => {
                        this.add_to_playlist(
                            vec![TrackRef::Online(track_id)],
                            snapshot.identity.user_id,
                            window,
                            cx,
                        );
                    }
                    crate::track_menu::Action::CopyTitle
                    | crate::track_menu::Action::CopyId
                    | crate::track_menu::Action::Share => {
                        if let Some(value) =
                            crate::track_menu::clipboard_value(action, &title, Some(track_id))
                        {
                            cx.write_to_clipboard(ClipboardItem::new_string(value));
                        }
                    }
                    crate::track_menu::Action::Comments | crate::track_menu::Action::SearchSame => {
                        let Some(action) = crate::track_menu::player_action(
                            action,
                            title.clone(),
                            artist.clone(),
                            Some(track_id),
                        ) else {
                            return;
                        };
                        cx.defer(move |cx| crate::actions::dispatch(action, cx));
                    }
                    crate::track_menu::Action::CopyFile => {
                        crate::file_clipboard::copy(
                            crate::file_clipboard::Source::Downloaded(track_id),
                            this.client.services.clone(),
                            cx,
                        );
                    }
                    _ => {}
                }
            });
        })
    }

    fn heading_calendar(&self, accent: u32, muted: u32) -> Div {
        // Archives roll at 06:00; the "today" calendar still shows the civil date.
        let selected = self.data.as_ref().map(|d| {
            if d.day == d.today {
                chrono::Local::now().format("%Y-%m-%d").to_string()
            } else {
                d.day.clone()
            }
        });
        let calendar = div()
            .size(px(112.))
            .rounded(px(16.))
            .border_1()
            .border_color(tint(accent, 0.15))
            .bg(tint(accent, 0.08))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .text_color(rgb(accent));
        if let Some(date) = selected.as_deref() {
            calendar
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(tint(muted, 0.6))
                        .child(crate::i18n::month_label(
                            date.get(5..7)
                                .and_then(|value| value.parse().ok())
                                .unwrap_or(0),
                            crate::i18n::Locale::current(),
                        )),
                )
                .child(
                    div()
                        .text_size(px(36.))
                        .line_height(px(45.))
                        .font_weight(FontWeight::BOLD)
                        .child(date.get(8..).unwrap_or_default().to_owned()),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(tint(muted, 0.6))
                        .child({
                            use chrono::Datelike;
                            chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
                                .map(|date| {
                                    [
                                        crate::tr!("daily.mon"),
                                        crate::tr!("daily.tue"),
                                        crate::tr!("daily.wed"),
                                        crate::tr!("daily.thu"),
                                        crate::tr!("daily.fri"),
                                        crate::tr!("daily.sat"),
                                        crate::tr!("daily.sun"),
                                    ]
                                        [date.weekday().num_days_from_monday() as usize]
                                })
                                .unwrap_or("")
                        }),
                )
        } else {
            calendar.child(icon(Icon::CalendarDays, 32., accent))
        }
    }

    fn heading_actions(
        &self,
        count: usize,
        colors: crate::theme::Colors,
        dates: Option<(String, Vec<String>)>,
        date_label: String,
        cx: &mut Context<Self>,
    ) -> Div {
        let owner = cx.entity().downgrade();
        div()
            .mt(px(4.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                ActionButton::labeled("daily-play", crate::tr!("cloud.play_all"), 36.)
                    .icon(Icon::Play)
                    .round()
                    .tonal(colors.accent)
                    .disabled(count == 0 || self.loading || self.action.is_some())
                    .on_click(
                        cx.listener(|this, _, _, cx| this.play(QueueAction::Play(0), false, cx)),
                    ),
            )
            .child(
                ActionButton::new(
                    "daily-more",
                    "assets.more",
                    Icon::MoreHorizontal,
                    36.,
                    colors.ink,
                )
                .round()
                .dropdown_menu(move |menu, _, _| {
                    let reload = owner.clone();
                    let batch = owner.clone();
                    menu.item(MenuItem::new(crate::tr!("daily.refresh")).on_click(
                        move |_, _, cx| {
                            let _ = reload.update(cx, |this, cx| this.load(None, true, cx));
                        },
                    ))
                    .item(
                        MenuItem::new(crate::tr!("cloud.batch_manage"))
                            .disabled(count == 0)
                            .on_click(move |_, _, cx| {
                                let _ = batch.update(cx, |this, cx| {
                                    this.selection.enter();
                                    cx.notify();
                                });
                            }),
                    )
                }),
            )
            .child(div().flex_1())
            .child({
                let owner = cx.entity().downgrade();
                ActionButton::labeled("daily-date", &date_label, 36.)
                    .icon(Icon::CalendarDays)
                    .round()
                    .trailing_icon(Icon::ChevronDown)
                    .disabled(dates.is_none())
                    .dropdown_menu(move |mut menu, _, _| {
                        if let Some((today, days)) = &dates {
                            for day in days {
                                let date = day.clone();
                                let owner = owner.clone();
                                menu = menu.item(
                                    MenuItem::new(if day == today {
                                        crate::tr!("daily.today").into()
                                    } else {
                                        day.clone()
                                    })
                                    .on_click(
                                        move |_, _, cx| {
                                            let _ = owner.update(cx, |this, cx| {
                                                this.load(Some(date.clone()), false, cx)
                                            });
                                        },
                                    ),
                                );
                            }
                        }
                        menu
                    })
            })
    }

    fn heading(&self, cx: &mut Context<Self>) -> Div {
        let colors = crate::theme::colors(cx);
        let count = self.data.as_ref().map_or(0, |d| d.tracks.len());
        let dates = self.data.as_ref().map(|d| {
            let mut days = d.days.clone();
            if !days.contains(&d.today) {
                days.insert(0, d.today.clone());
            }
            (d.today.clone(), days)
        });
        let date_label = self
            .data
            .as_ref()
            .filter(|d| d.day != d.today)
            .map(|d| crate::i18n::date_label(&d.day, crate::i18n::Locale::current()))
            .unwrap_or_else(|| crate::tr!("daily.today").into());
        let subtitle = self
            .data
            .as_ref()
            .filter(|d| d.day != d.today)
            .map(|d| d.day.clone())
            .unwrap_or_else(|| crate::tr!("daily.based_on_your_music_taste").into());
        div()
            .px(px(20.))
            .pt(px(8.))
            .pb(px(12.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(20.))
            .child(self.heading_calendar(colors.accent, colors.muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(12.))
                            .child(
                                div()
                                    .text_size(px(30.))
                                    .line_height(px(36.))
                                    .font_weight(FontWeight::BOLD)
                                    .child(label(crate::tr!("assets.daily_picks"))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .text_size(px(14.))
                                    .text_color(tint(colors.muted, 0.6))
                                    .child(icon(Icon::Music, 14., colors.muted).opacity(0.6))
                                    .child(crate::tf!("daily.songs", count = count)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .text_color(tint(colors.muted, 0.7))
                            .child(subtitle),
                    )
                    .child(self.heading_actions(count, colors, dates, date_label, cx)),
            )
    }
}
impl Render for DailyView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.data.as_ref().map_or(0, |d| d.tracks.len());
        let current_song = (count > 0)
            .then(|| self.client.state.snapshot().playback.track_id)
            .flatten();
        self.scroll
            .sync(count, 1, px(crate::track_row::row_height(cx)));
        let mut page = div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.heading(cx))
            .children(self.picker.clone());
        let retry = |cx: &mut Context<Self>| {
            ActionButton::labeled("daily-retry", crate::tr!("cloud.retry"), 30.)
                .icon(Icon::Refresh)
                .on_click(cx.listener(|this, _, _, cx| this.load(None, true, cx)))
        };
        if count == 0 || self.identity.user_id.is_none() {
            let failed = self.error.is_some();
            let message: crate::i18n::Message = if let Some(error) = &self.error {
                error.clone()
            } else if self.identity.user_id.is_none() {
                crate::tr!("daily.sign_in_to_see_daily_recommendations").into()
            } else if self.loading {
                crate::tr!("daily.loading").into()
            } else {
                crate::tr!("daily.no_daily_recommendations_available").into()
            };
            let content = div()
                .child(label(message))
                .when(failed, |el| el.child(retry(cx)));
            return page.child(crate::surface::state(
                Some(Icon::CalendarDays),
                content,
                failed,
                cx,
            ));
        }
        if let Some(error) = &self.error {
            page = page.child(
                div()
                    .px(px(20.))
                    .py(px(8.))
                    .flex()
                    .gap(px(12.))
                    .child(error.clone())
                    .child(retry(cx)),
            );
        }
        page.child(if self.selection.active {
            let mut actions = crate::batch_toolbar::TRACK_ACTIONS.to_vec();
            if crate::downloads::enabled(cx) {
                actions.push(crate::batch_toolbar::DOWNLOAD);
            }
            crate::batch_toolbar::BatchToolbar {
                count: self.selection.len(),
                all: self.selection.all_visible(count),
                busy: self.action.is_some(),
                actions: &actions,
            }
            .render(window, cx, Self::batch_action)
        } else {
            crate::track_row::heading(true, false, cx)
        })
        .child(
            div().flex_1().min_h_0().child(
                self.scroll
                    .render("daily-list", cx, move |this, row, window, cx| {
                        if row == count {
                            return crate::paged_list::footer(crate::tr!("cloud.no_more"), cx)
                                .into_any_element();
                        }
                        let Some(entry) = this
                            .data
                            .as_ref()
                            .and_then(|data| data.tracks.get(row))
                            .cloned()
                        else {
                            return div().into_any_element();
                        };
                        let presentation = crate::online_track::presentation(
                            &entry,
                            row,
                            current_song,
                            &this.client,
                            crate::online_track::PresentationOptions {
                                show_album: true,
                                metadata_links: !this.selection.active,
                            },
                            window,
                            cx,
                        );
                        if this.selection.active {
                            let id = entry.id;
                            let selected = this.selection.contains(id);
                            let toggle = cx.listener(move |this, _, _, cx| {
                                this.selection.toggle_visible(id);
                                cx.notify();
                            });
                            presentation
                                .render_selection(Some(selected), window, cx, toggle)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.selection.toggle_visible(id);
                                    cx.notify();
                                }))
                                .into_any_element()
                        } else {
                            let owner = cx.entity().downgrade();
                            let Some(snapshot) = this.snapshot() else {
                                return div().into_any_element();
                            };
                            let menu_entry = entry.clone();
                            let id = entry.id;
                            let play = cx.listener(move |this, _, _, cx| {
                                if let Some(scope) =
                                    this.client.row_play_scope(current_song == Some(id), cx)
                                {
                                    this.play_row(row, id, scope, cx);
                                }
                            });
                            let row_element = presentation.render(window, cx, play);
                            crate::online_track::on_double_click(
                                row_element,
                                cx,
                                move |this, cx| this.play(QueueAction::Play(row), false, cx),
                            )
                            .context_menu(move |menu, _, cx| {
                                Self::row_menu(
                                    menu,
                                    owner.clone(),
                                    snapshot.clone(),
                                    row,
                                    menu_entry.clone(),
                                    cx,
                                )
                            })
                            .into_any_element()
                        }
                    })
                    .h_full(),
            ),
        )
    }
}
