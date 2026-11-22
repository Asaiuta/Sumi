use super::*;
use crate::{
    assets::icon,
    controls::{ActionButton, tint},
    menu::{ContextMenuExt, DropdownMenu, MenuItem},
    typography::label,
};
use lyne_app::application::ncm::queue::QueueAction;

impl DailyView {
    fn heading(&self, cx: &mut Context<Self>) -> Div {
        let colors = crate::theme::colors(cx);
        let count = self.data.as_ref().map_or(0, |d| d.tracks.len());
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
            .border_color(tint(colors.accent, 0.15))
            .bg(tint(colors.accent, 0.08))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .text_color(rgb(colors.accent));
        let calendar = if let Some(date) = selected.as_deref() {
            calendar
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(tint(colors.muted, 0.6))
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
                        .text_color(tint(colors.muted, 0.6))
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
            calendar.child(icon("assets.daily_picks", 32., colors.accent))
        };
        let owner = cx.entity().downgrade();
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
        div()
            .px(px(20.))
            .pt(px(8.))
            .pb(px(12.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(20.))
            .child(calendar)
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
                                    .child(icon("assets.tracks", 14., colors.muted).opacity(0.6))
                                    .child(crate::tf!("daily.songs", count = count)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .text_color(tint(colors.muted, 0.7))
                            .child(
                                self.data
                                    .as_ref()
                                    .filter(|d| d.day != d.today)
                                    .map(|d| d.day.clone())
                                    .unwrap_or_else(|| {
                                        crate::tr!("daily.based_on_your_music_taste").into()
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .mt(px(4.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                ActionButton::labeled(
                                    "daily-play",
                                    crate::tr!("cloud.play_all"),
                                    "assets.play",
                                    36.,
                                )
                                .round()
                                .tonal(colors.accent)
                                .disabled(count == 0 || self.loading || self.action.is_some())
                                .on_click(cx.listener(
                                    |this, _, _, cx| this.play(QueueAction::Play(0), false, cx),
                                )),
                            )
                            .child(
                                ActionButton::new("daily-more", "assets.more", 36., colors.ink)
                                    .round()
                                    .dropdown_menu(move |menu, _, _| {
                                        let reload = owner.clone();
                                        let batch = owner.clone();
                                        menu.item(
                                            MenuItem::new(crate::tr!("daily.refresh")).on_click(
                                                move |_, _, cx| {
                                                    let _ = reload.update(cx, |this, cx| {
                                                        this.load(None, true, cx)
                                                    });
                                                },
                                            ),
                                        )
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
                                ActionButton::labeled(
                                    "daily-date",
                                    &date_label,
                                    "assets.daily_picks",
                                    36.,
                                )
                                .round()
                                .trailing_icon("assets.expand_options")
                                .disabled(dates.is_none())
                                .dropdown_menu(
                                    move |mut menu, _, _| {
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
                                                    .on_click(move |_, _, cx| {
                                                        let _ = owner.update(cx, |this, cx| {
                                                            this.load(Some(date.clone()), false, cx)
                                                        });
                                                    }),
                                                );
                                            }
                                        }
                                        menu
                                    },
                                )
                            }),
                    ),
            )
    }
}
impl Render for DailyView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.data.as_ref().map_or(0, |d| d.tracks.len());
        self.scroll
            .sync(count, 1, px(crate::track_row::row_height(cx)));
        let colors = crate::theme::colors(cx);
        let mut page = div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.heading(cx))
            .child(self.picker.clone());
        if let Some(error) = &self.error {
            page = page.child(
                div()
                    .px(px(20.))
                    .py(px(8.))
                    .flex()
                    .gap(px(12.))
                    .child(error.clone())
                    .child(
                        ActionButton::labeled(
                            "daily-retry",
                            crate::tr!("cloud.retry"),
                            "assets.refresh",
                            30.,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.load(None, true, cx))),
                    ),
            );
        }
        if count == 0 || self.identity.0.is_none() {
            let message = if self.identity.0.is_none() {
                crate::tr!("daily.sign_in_to_see_daily_recommendations")
            } else if self.loading {
                crate::tr!("daily.loading")
            } else if self.error.is_some() {
                crate::tr!("daily.could_not_load_daily_recommendations")
            } else {
                crate::tr!("daily.no_daily_recommendations_available")
            };
            return page.child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .text_color(tint(colors.muted, 0.5))
                    .child(icon("assets.daily_picks", 48., colors.muted).opacity(0.2))
                    .child(label(message)),
            );
        }
        page.child(if self.selection.active {
            let mut actions = crate::batch_toolbar::TRACK_ACTIONS.to_vec();
            if crate::downloads::enabled(cx) { actions.push(crate::batch_toolbar::DOWNLOAD); }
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
                        let Some(entry) = this.data.as_ref().and_then(|data| data.tracks.get(row))
                        else {
                            return div().into_any_element();
                        };
                        let entry: crate::ncm::Entry = entry.clone().into();
                        let current = this.client.playback.lock().ok().and_then(|p| p.track_id);
                        let presentation = crate::online_track::presentation(
                            &entry,
                            row,
                            current,
                            &this.client,
                            crate::online_track::PresentationOptions {
                                show_album: true,
                                metadata_links: !this.selection.active,
                            },
                            window,
                            cx,
                        );
                        if this.selection.active {
                            let Some(id) = entry.id.track() else {
                                return div().into_any_element();
                            };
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
                            let identity = this.identity;
                            let day = this.data.as_ref().map(|data|data.day.clone());
                            let title = entry.name.clone();
                            let track_id = entry.id.track();
                            let play = cx.listener(move |this, _, _, cx| {
                                this.play(QueueAction::Play(row), false, cx)
                            });
                            presentation
                                .render(window, cx, play)
                                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                    if event.click_count() == 2 {
                                        this.play(QueueAction::Play(row), false, cx);
                                    }
                                }))
                                .context_menu(move |mut menu, _, _| {
                                    for (text, action) in [(crate::tr!("daily.play_now"),QueueAction::Play(row)),(crate::tr!("daily.play_next"),QueueAction::Next),(crate::tr!("daily.add_to_queue"),QueueAction::Append)] {
                                        let owner=owner.clone(); let day=day.clone();
                                        menu=menu.item(MenuItem::new(text).on_click(move |_,_,cx| {
                                            let _=owner.update(cx,|this,cx| {
                                                if this.identity!=identity || this.data.as_ref().map(|data|&data.day)!=day.as_ref() {return;}
                                                match action {
                                                    QueueAction::Play(_) => this.play(action,false,cx),
                                                    _ => if let Some(track)=this.data.as_ref().and_then(|data|data.tracks.get(row)).cloned() {this.submit(vec![track],action,cx);}
                                                }
                                            });
                                        }));
                                    }
                                    let owner=owner.clone(); let day=day.clone(); let title=title.clone();
                                    crate::player::track_menu::build(menu.separator(),crate::player::track_menu::Context {
                                        title:title.clone(),track_id,can_add:true,player_actions:false,local_actions:false,local_path:None,media_id:None,copy_label:crate::tr!("daily.copy_track_title"),
                                    },move |action,window,cx| {
                                        use crate::player::track_menu::Action;
                                        let _=owner.update(cx,|this,cx| {
                                            if this.identity!=identity || this.data.as_ref().map(|data|&data.day)!=day.as_ref() {return;}
                                            match action {
                                                Action::AddToPlaylist => if let Some(id)=track_id { this.picker.update(cx,|picker,cx|picker.open(vec![TrackRef::Online(id)],identity.0,window,cx)); },
                                                Action::CopyTitle => cx.write_to_clipboard(ClipboardItem::new_string(title.clone())),
                                                Action::CopyId => if let Some(id)=track_id {cx.write_to_clipboard(ClipboardItem::new_string(id.local().to_string()));},
                                                Action::Share => if let Some(id)=track_id {cx.write_to_clipboard(ClipboardItem::new_string(format!("https://music.163.com/song?id={}",id.local())));},
                                                _ => {}
                                            }
                                        });
                                    })
                                })
                                .into_any_element()
                        }
                    })
                    .h_full(),
            ),
        )
    }
}
