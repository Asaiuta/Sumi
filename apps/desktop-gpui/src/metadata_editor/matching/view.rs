//! Candidate presentation and editor actions; requests never run while rendering.
use super::*;
use crate::theme::tokens;

impl MetadataEditor {
    pub(in crate::metadata_editor) fn match_panel(
        &self,
        p: &Presentation,
        disabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let colors = crate::theme::colors(cx);
        let mut panel = div()
            .p(p.unit(12.))
            .rounded(p.unit(8.))
            .bg(crate::controls::tint(colors.ink, 0.03))
            .flex()
            .flex_col()
            .gap(p.unit(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(p.unit(8.))
                    .child(div().flex_1().child(crate::tr!("metadata_editor.match_tags_and_artwork_online")))
                    .child(
                        div()
                            .w(p.unit(96.))
                            .text_size(p.unit(12.))
                            .child(crate::tr!("metadata_editor.netease_music")),
                    )
                    .child(
                        ActionButton::labeled(
                            "tag-match",
                            if self.bulk {
                                crate::tr!("metadata_editor.batch_match")
                            } else {
                                crate::tr!("metadata_editor.match_online")
                            },
                            32.,
                        )
                        .scaled(p.scale)
                        .disabled(disabled)
                        .on_click(cx.listener(|this, _, _, cx| this.search(cx))),
                    ),
            )
            .child(
                div()
                    .text_size(p.unit(12.))
                    .text_color(crate::controls::tint(colors.ink, 0.5))
                    .child(crate::tr!("metadata_editor.select_a_candidate_to_preview_changes_unselected_tracks_will_s")),
            );
        if let Some(draft) = self.drafts.get(self.current) {
            if let Some(error) = &draft.error {
                panel = panel.child(div().text_color(rgb(tokens::ERROR)).child(error.clone()));
            }
            let mut choices = div()
                .id("tag-candidates")
                .max_h(p.unit(224.))
                .overflow_y_scroll()
                .flex()
                .flex_col();
            for (index, entry) in draft
                .matches
                .iter()
                .flat_map(|matches| &matches.entries)
                .enumerate()
            {
                let image = entry
                    .cover
                    .as_deref()
                    .and_then(|url| self.client.covers.get(url, 40., window));
                choices = choices.child(
                    gpui_kit::base::Button::new(("tag-candidate", index))
                        .accessibility_label(crate::tf!(
                            "metadata_editor.apply_candidate",
                            a0 = entry.name,
                            a1 = entry.artist
                        ))
                        .disabled(disabled)
                        .p(p.unit(8.))
                        .rounded(p.unit(6.))
                        .cursor_pointer()
                        .hover(|s| s.bg(crate::controls::tint(colors.ink, 0.06)))
                        .flex()
                        .items_center()
                        .gap(p.unit(8.))
                        .opacity(
                            if candidate::duration_mismatch(draft.duration, entry.duration) {
                                0.45
                            } else {
                                1.
                            },
                        )
                        .child(crate::cover_image::zoomed(
                            image,
                            false,
                            40. * p.scale,
                            4.,
                            1.,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(entry.name.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(p.unit(12.))
                                        .text_color(crate::controls::tint(colors.ink, 0.5))
                                        .child(format!("{} · {}", entry.artist, entry.album)),
                                ),
                        )
                        .child(format!(
                            "{}:{:02}",
                            entry.duration.max(0.) as u64 / 60,
                            entry.duration.max(0.) as u64 % 60
                        ))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if this.task.is_none() {
                                this.apply_candidate(index, w, cx);
                            }
                        })),
                );
            }
            panel = panel.child(choices);
        }
        panel
    }
}
