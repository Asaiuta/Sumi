use super::{Change, Changed, Sources};
use crate::theme::tokens;
use crate::{
    controls::ActionButton,
    modal::{FocusRestore, Presentation},
    text_input::{FieldSurface, TextInput},
    typography::label,
};
use gpui_kit::{
    base::{Dialog, actions::Confirm},
    component::input::{InputEvent, InputState},
    prelude::FluentBuilder,
    *,
};
use sumi_application::application::webdav::{SaveSource, WebDavSourceRecord};

pub struct SourceEditor {
    model: Entity<Sources>,
    open: bool,
    connection_test: Option<Task<()>>,
    test_result: Option<bool>,
    key: String,
    deleting: Option<WebDavSourceRecord>,
    fields: [Entity<InputState>; 4],
    focus: FocusHandle,
    restore: FocusRestore,
    _subscriptions: Vec<Subscription>,
}
impl SourceEditor {
    pub fn new(model: Entity<Sources>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let fields = std::array::from_fn(|i| {
            cx.new(|cx| {
                crate::text_input::localized_state(
                    [
                        "media_sources.friendly_name_for_this_server",
                        "https://music.example.com/dav",
                        "",
                        "",
                    ][i],
                    window,
                    cx,
                )
                .masked(i == 3)
            })
        });
        let mut subscriptions = fields
            .iter()
            .map(|field| {
                cx.subscribe(field, |this, _, event, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.test_result = None;
                        cx.notify();
                    }
                })
            })
            .collect::<Vec<_>>();
        subscriptions.push(cx.observe(&model, |_, _, cx| cx.notify()));
        subscriptions.push(
            cx.subscribe_in(&model, window, |this, _, event, window, cx| {
                if (this.open && matches!(event, Changed::Saved))
                    || (this.deleting.is_some() && matches!(event, Changed::Updated))
                {
                    this.close(window, cx);
                }
            }),
        );
        Self {
            model,
            open: false,
            connection_test: None,
            test_result: None,
            key: String::new(),
            deleting: None,
            fields,
            focus: cx.focus_handle(),
            restore: FocusRestore::default(),
            _subscriptions: subscriptions,
        }
    }
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).busy() {
            return;
        }
        self.key = format!("native-{:016x}", rand::random::<u64>());
        for field in &self.fields {
            field.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.model.update(cx, |model, _| model.error = None);
        self.restore.capture(window, cx);
        self.open = true;
        window.focus(&self.fields[0].focus_handle(cx), cx);
        cx.notify();
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.test_result = None;
        self.connection_test = None;
        self.deleting = None;
        self.fields[3].update(cx, |s, cx| s.set_value("", window, cx));
        self.restore.restore_if_owned_by(&self.focus, window, cx);
        cx.notify();
    }
    pub fn delete(
        &mut self,
        source: WebDavSourceRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.model.read(cx).busy() {
            return;
        }
        self.deleting = Some(source);
        self.restore.capture(window, cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }
    fn valid(&self, cx: &App) -> bool {
        !self.fields[0].read(cx).value().trim().is_empty()
            && !self.fields[1].read(cx).value().trim().is_empty()
    }
    fn draft(&self, cx: &App) -> SaveSource {
        let values = self
            .fields
            .each_ref()
            .map(|s| s.read(cx).value().to_string());
        let [name, url, user, password] = values;
        SaveSource {
            source_key: self.key.clone(),
            display_name: Some(name.trim().into()),
            base_url: url.trim().into(),
            username: (!user.is_empty()).then_some(user),
            password: (!password.is_empty()).then_some(password),
            make_default: self.model.read(cx).current().is_none(),
        }
    }

    fn test_connection(&mut self, cx: &mut Context<Self>) {
        if !self.open
            || self.connection_test.is_some()
            || self.fields[1].read(cx).value().trim().is_empty()
        {
            return;
        }
        let service = self.model.read(cx).client.services.webdav();
        let request = service.test_connection(self.draft(cx));
        self.test_result = None;
        self.connection_test = Some(cx.spawn(async move |this, cx| {
            let ok = match request {
                Ok(ticket) => ticket.result().await.is_ok(),
                Err(_) => false,
            };
            let _ = this.update(cx, |this, cx| {
                this.connection_test = None;
                this.test_result = Some(ok);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if !self.open
            || !self.valid(cx)
            || self.model.read(cx).busy()
            || self.connection_test.is_some()
        {
            return;
        }
        let source = self.draft(cx);
        self.model
            .update(cx, |model, cx| model.change(Change::Save(source), cx));
    }
}
impl Render for SourceEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = cx.entity().downgrade();
        let confirmation = crate::confirmation::Confirmation::new(
            "source-delete",
            self.deleting.is_some(),
            crate::tr!("assets.delete_media_source"),
            self.model.read(cx).error.clone().unwrap_or_else(|| {
                crate::tm!(
                    "media_sources.delete_the_connection_for_files_on_the_server_will_not_be_dele",
                    a0 = self
                        .deleting
                        .as_ref()
                        .map(|s| s.display_name.as_str())
                        .unwrap_or_default()
                )
            }),
            self.focus.clone(),
            move |confirmed, window, cx| {
                let _ = owner.update(cx, |this, cx| {
                    if confirmed {
                        if let Some(source) = &this.deleting {
                            let key = source.source_key.clone();
                            this.model
                                .update(cx, |m, cx| m.change(Change::Delete(key), cx));
                        }
                    } else {
                        this.close(window, cx);
                    }
                });
            },
        )
        .busy(self.model.read(cx).busy())
        .layer(2, self.deleting.is_some());
        let p = Presentation::sample("source-editor", self.open, window, cx);
        if !p.visible {
            return div().absolute().child(confirmation);
        }
        let colors = crate::theme::colors(cx);
        let busy = self.model.read(cx).busy() || self.connection_test.is_some();
        let mut content = div()
            .id("source-form")
            .min_h_0()
            .overflow_y_scroll()
            .px(p.unit(20.));
        for (i, name) in [
            crate::tr!("media_sources.name"),
            crate::tr!("media_sources.server_url"),
            crate::tr!("media_sources.username"),
            crate::tr!("media_sources.password"),
        ]
        .into_iter()
        .enumerate()
        {
            content = content
                .child(div().mt(p.unit(12.)).mb(p.unit(6.)).child(label(name)))
                .child(crate::text_input::field(
                    [
                        "source-name",
                        "source-url",
                        "source-user",
                        "source-password",
                    ][i],
                    TextInput::new(&self.fields[i]).disabled(busy),
                    busy,
                    FieldSurface {
                        scale: p.scale,
                        background: colors.surface,
                    },
                    window,
                    cx,
                ));
        }
        if let Some(ok) = self.test_result {
            content = content.child(div().mt(p.unit(8.)).child(label(if ok {
                crate::tr!("media_sources.connection_ok")
            } else {
                crate::tr!("media_sources.connection_failed")
            })));
        }
        let popup = p
            .frame(
                crate::tr!("assets.add_media_source"),
                520.,
                busy,
                window,
                cx,
            )
            .child(content)
            .when_some(self.model.read(cx).error.clone(), |el, error| {
                el.child(
                    div()
                        .px(p.unit(20.))
                        .pt(p.unit(8.))
                        .text_color(rgb(tokens::ERROR))
                        .child(label(error)),
                )
            })
            .child(
                p.footer()
                    .child(p.cancel(busy))
                    .child(
                        ActionButton::labeled(
                            "source-test",
                            crate::tr!("settings.option_test_server"),
                            36.,
                        )
                        .scaled(p.scale)
                        .disabled(busy || self.fields[1].read(cx).value().trim().is_empty())
                        .on_click(cx.listener(|this, _, _, cx| this.test_connection(cx))),
                    )
                    .child(
                        ActionButton::labeled("source-save", crate::tr!("media_sources.save"), 36.)
                            .solid(colors.accent, colors.on_accent)
                            .scaled(p.scale)
                            .disabled(busy || !self.valid(cx))
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(Confirm { secondary: false }), cx)
                            }),
                    ),
            );
        let deleting = self.deleting.is_some();
        let owner = cx.entity().downgrade();
        let open = self.open;
        div()
            .absolute()
            .child(
                Dialog::new(cx)
                    .layer(2, !deleting)
                    .focus_handle(self.focus.clone())
                    .on_ok(move |_, _, _| open && !deleting && !busy)
                    .on_cancel(move |_, _, _| open && !deleting && !busy)
                    .request_close(move |confirmed, window, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            if confirmed {
                                this.save(cx);
                            } else {
                                this.close(window, cx);
                            }
                        });
                    })
                    .backdrop(p.backdrop())
                    .popup(popup),
            )
            .child(confirmation)
    }
}
