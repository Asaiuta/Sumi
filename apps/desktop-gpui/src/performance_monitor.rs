use crate::assets::Icon;
use crate::preferences::{self, Preferences};
use gpui_kit::{
    base::{Button, Placement},
    *,
};
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Controller {
    window: Option<WindowHandle<Monitor>>,
    opening: Option<Task<()>>,
    main_renders: Cell<u32>,
}
impl Global for Controller {}

pub(crate) fn init(main: AnyWindowHandle, cx: &mut App) {
    cx.set_global(Controller::default());
    let mut enabled = cx.global::<Preferences>().show_performance_monitor;
    cx.observe_global::<Preferences>(move |cx| {
        let next = cx.global::<Preferences>().show_performance_monitor;
        if enabled != next {
            enabled = next;
            cx.defer(move |cx| sync(main, cx));
        }
    })
    .detach();
    cx.on_window_closed(|cx, id| {
        let owner = cx.global_mut::<Controller>();
        if owner.window.is_some_and(|handle| handle.window_id() == id) {
            owner.window = None;
            preferences::change(cx, |p| p.show_performance_monitor = false);
        }
    })
    .detach();
    cx.on_app_quit(|cx| {
        close(cx);
        async {}
    })
    .detach();
    cx.defer(move |cx| sync(main, cx));
}

fn close(cx: &mut App) {
    let handle = {
        let owner = cx.global_mut::<Controller>();
        owner.opening = None;
        owner.window.take()
    };
    if let Some(handle) = handle {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}

fn sync(main: AnyWindowHandle, cx: &mut App) {
    let enabled = cx.global::<Preferences>().show_performance_monitor;
    let active = {
        let owner = cx.global::<Controller>();
        owner.window.is_some() || owner.opening.is_some()
    };
    if enabled == active {
        return;
    }
    if !enabled {
        close(cx);
        return;
    }

    let display = main
        .update(cx, |_, window, cx| window.display(cx))
        .ok()
        .flatten()
        .or_else(|| cx.primary_display());
    let size = size(px(284.), px(112.));
    let bounds = display.as_ref().map_or_else(
        || Bounds::centered(None, size, cx),
        |display| {
            let area = display.visible_bounds();
            Bounds::new(
                point(area.right() - size.width - px(20.), area.top() + px(24.)),
                size,
            )
        },
    );
    cx.global::<Controller>().main_renders.set(0);
    let opening = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            display_id: display.map(|display| display.id()),
            titlebar: None,
            kind: WindowKind::PopUp,
            focus: false,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        },
        |window, cx| cx.new(|cx| Monitor::new(window, cx)),
    );
    let task = cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| {
            cx.global_mut::<Controller>().opening = None;
            let keep = cx.global::<Preferences>().show_performance_monitor;
            match opened {
                Ok(handle) if keep => {
                    cx.global_mut::<Controller>().window = Some(handle);
                }
                Ok(handle) => {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                }
                Err(error) if keep => {
                    crate::feedback::show(
                        crate::i18n::error(&error)
                            .context("settings.performance_monitor_open_error", "error"),
                        true,
                        cx,
                    );
                    preferences::change(cx, |p| p.show_performance_monitor = false);
                }
                Err(_) => {}
            }
        });
    });
    cx.global_mut::<Controller>().opening = Some(task);
}

pub(crate) fn record_main_render(cx: &App) {
    let owner = cx.global::<Controller>();
    if owner.window.is_some() {
        owner
            .main_renders
            .set(owner.main_renders.get().saturating_add(1));
    }
}

struct Reading {
    renders_per_second: f64,
    private_working_set_bytes: Option<u64>,
}

struct Monitor {
    reading: Option<Reading>,
    _sampling: Task<()>,
}

impl Monitor {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        window.set_window_title(crate::tr!("settings.option_show_performance_monitor"));
        let mut locale = cx.global::<Preferences>().locale;
        cx.observe_global_in::<Preferences>(window, move |_, window, cx| {
            let next = cx.global::<Preferences>().locale;
            if locale != next {
                locale = next;
                window.set_window_title(crate::tr!("settings.option_show_performance_monitor"));
            }
        })
        .detach();
        let executor = cx.background_executor().clone();
        let sampling = cx.spawn(async move |this, cx| {
            let mut start = Instant::now();
            loop {
                executor.timer(Duration::from_secs(1)).await;
                let private_working_set_bytes = executor
                    .spawn(async {
                        sumi_application::diagnostics::process_private_working_set_bytes()
                    })
                    .await;
                if this
                    .update(cx, |this, cx| {
                        let now = Instant::now();
                        let renders = cx.global::<Controller>().main_renders.take();
                        this.reading = Some(Reading {
                            renders_per_second: f64::from(renders)
                                / now.duration_since(start).as_secs_f64(),
                            private_working_set_bytes,
                        });
                        start = now;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            reading: None,
            _sampling: sampling,
        }
    }
}

impl Render for Monitor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = crate::theme::colors(cx);
        let (renders, memory) = self.reading.as_ref().map_or_else(
            || ("—".to_owned(), "—".to_owned()),
            |reading| {
                (
                    format!("{:.0}", reading.renders_per_second),
                    reading.private_working_set_bytes.map_or_else(
                        || "—".to_owned(),
                        |bytes| format!("{:.1} MiB", bytes as f64 / (1024. * 1024.)),
                    ),
                )
            },
        );
        let memory_row = crate::tooltip::hint(
            "performance-monitor-memory",
            metric(crate::tr!("settings.performance_monitor_memory"), memory)
                .relative()
                .id("performance-monitor-memory"),
            crate::tr!("settings.performance_monitor_memory_hint"),
            Placement::Top,
            window,
            cx,
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(colors.page))
            .border_1()
            .border_color(rgb(colors.border))
            .font(crate::theme::app_font(cx))
            .text_size(px(13.))
            .text_color(rgb(colors.ink))
            .child(
                div()
                    .h(px(34.))
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(rgb(colors.border))
                    .child(
                        crate::window_chrome::drag_region()
                            .flex_1()
                            .h_full()
                            .flex()
                            .items_center()
                            .px(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(crate::tr!("settings.option_show_performance_monitor")),
                    )
                    .child(
                        Button::new("close-performance-monitor")
                            .accessibility_label(crate::tr!("account.close"))
                            .w(px(34.))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |style| style.bg(rgb(colors.surface)))
                            .child(crate::assets::icon(Icon::Close, 14., colors.ink))
                            .on_click(|_, window, _| window.remove_window()),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .child(metric(
                        crate::tr!("settings.performance_monitor_renders"),
                        renders,
                    ))
                    .child(memory_row),
            )
    }
}

fn metric(label: &'static str, value: String) -> Div {
    div()
        .flex()
        .items_baseline()
        .justify_between()
        .child(label)
        .child(div().font_weight(FontWeight::SEMIBOLD).child(value))
}
