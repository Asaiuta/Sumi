//! Close-button choice. System close is handled by the native lifecycle owner.
use crate::{
    actions::{self, Action},
    controls::{self, ActionButton},
    modal::Presentation,
    preferences::{self, CloseAction, Preferences},
};
use gpui_kit::{
    base::{Dialog, RadioGroup, actions::Confirm},
    *,
};

pub struct CloseDialog {
    open: bool,
    choice: CloseAction,
    remember: bool,
    focus: FocusHandle,
    restore_focus: Option<FocusHandle>,
}

impl CloseDialog {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            open: false,
            choice: CloseAction::default(),
            remember: false,
            focus: cx.focus_handle(),
            restore_focus: None,
        }
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            return;
        }
        self.choice = cx.global::<Preferences>().close_action;
        self.remember = false;
        self.restore_focus = window.focused(cx);
        self.open = true;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn finish(&mut self, confirm: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        if let Some(focus) = self.restore_focus.take() {
            focus.focus(window, cx);
        }
        if confirm {
            if self.remember {
                preferences::change(cx, |preferences| {
                    preferences.close_action = self.choice;
                    preferences.remember_close_choice = true;
                });
            }
            actions::dispatch(
                match self.choice {
                    CloseAction::Quit => Action::Quit,
                    CloseAction::Hide => Action::HideWindow,
                },
                cx,
            );
        }
        cx.notify();
    }
}

impl Render for CloseDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let presentation = Presentation::sample("close-window", self.open, window, cx);
        if !presentation.visible {
            return div().into_any_element();
        }
        let open = self.open;
        let owner = cx.entity().downgrade();
        let mut options = RadioGroup::new("close-choice")
            .flex()
            .flex_col()
            .gap(presentation.unit(12.));
        for (index, choice) in CloseAction::ALL.into_iter().enumerate() {
            let owner = cx.entity().downgrade();
            options = options.child(
                controls::radio(
                    ("close-option", index),
                    CloseAction::labels()[index],
                    self.choice == choice,
                    presentation.scale,
                    window,
                    cx,
                )
                .set_position(index + 1, 2)
                .on_change(move |selected, _, _, cx| {
                    if selected {
                        let _ = owner.update(cx, |this, cx| {
                            this.choice = choice;
                            cx.notify();
                        });
                    }
                }),
            );
        }
        let remember = cx.entity().downgrade();
        let colors = crate::theme::colors(cx);
        Dialog::new(cx)
            .focus_handle(self.focus.clone())
            .layer(1, true)
            .on_ok(move |_, _, _| open)
            .on_cancel(move |_, _, _| open)
            .request_close(move |confirm, window, cx| {
                let _ = owner.update(cx, |this, cx| this.finish(confirm, window, cx));
            })
            .backdrop(presentation.backdrop())
            .popup(
                presentation
                    .frame_with_description(
                        crate::tr!("close.close_window"),
                        Some(crate::tr!("close.choose_what_to_do_this_time").into()),
                        420.,
                        false,
                        window,
                        cx,
                    )
                    .child(
                        div()
                            .px(presentation.unit(20.))
                            .flex()
                            .flex_col()
                            .gap(presentation.unit(16.))
                            .child(options)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(presentation.unit(8.))
                                    .child(
                                        controls::checkbox(
                                            "remember-close",
                                            crate::tr!("close.remember_my_choice_don_t_ask_again"),
                                            self.remember,
                                            false,
                                            window,
                                            cx,
                                        )
                                        .on_change(
                                            move |value, _, _, cx| {
                                                let _ = remember.update(cx, |this, cx| {
                                                    this.remember = value
                                                        == gpui_kit::base::CheckboxState::Checked;
                                                    cx.notify();
                                                });
                                            },
                                        ),
                                    )
                                    .child(crate::typography::label(crate::tr!(
                                        "close.remember_my_choice_don_t_ask_again"
                                    ))),
                            ),
                    )
                    .child(
                        presentation
                            .footer()
                            .child(presentation.cancel(false))
                            .child(
                                ActionButton::labeled(
                                    "confirm-close",
                                    crate::tr!("close.confirm"),
                                    "",
                                    36.,
                                )
                                .solid(colors.ink, colors.bright)
                                .scaled(presentation.scale)
                                .on_click(|_, window, cx| {
                                    window
                                        .dispatch_action(Box::new(Confirm { secondary: false }), cx)
                                }),
                            ),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{CloseAction, Preferences};

    #[test]
    fn close_defaults_are_explicit_in_current_preferences() {
        let preferences = Preferences {
            remember_window_state: false,
            ..Preferences::default()
        };
        assert_eq!(preferences.close_action, CloseAction::Hide);
        assert!(!preferences.remember_close_choice);
        assert!(!preferences.remember_window_state);
    }

    #[test]
    fn remembered_exit_survives_preference_round_trip() {
        let preferences = Preferences {
            close_action: CloseAction::Quit,
            remember_close_choice: true,
            ..Default::default()
        };
        let saved = serde_json::to_vec(&preferences).unwrap();
        let restored: Preferences = serde_json::from_slice(&saved).unwrap();
        assert_eq!(restored.close_action, CloseAction::Quit);
        assert!(restored.remember_close_choice);
    }
}
