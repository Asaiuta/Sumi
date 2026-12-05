use gpui_kit::*;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Monitor {
    frames: u32,
    reading: Option<Reading>,
}

struct Reading {
    frames_per_second: f64,
    memory_mib: Option<u64>,
}

impl Monitor {
    pub fn record_frame(&mut self) {
        self.frames = self.frames.saturating_add(1);
    }

    pub fn sample(&mut self, elapsed: Duration, memory_bytes: Option<u64>) {
        let frames = std::mem::take(&mut self.frames);
        self.reading = Some(Reading {
            frames_per_second: f64::from(frames) / elapsed.as_secs_f64(),
            memory_mib: memory_bytes.map(|bytes| bytes / (1024 * 1024)),
        });
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn element(&self, cx: &App) -> Div {
        let colors = crate::theme::colors(cx);
        let text = self.reading.as_ref().map_or_else(
            || crate::tr!("settings.performance_monitor_sampling").to_owned(),
            |reading| {
                let fps = format!("{:.0}", reading.frames_per_second);
                let memory = reading
                    .memory_mib
                    .map_or_else(|| "—".to_owned(), |mib| format!("{mib} MiB"));
                crate::tf!(
                    "settings.performance_monitor_reading",
                    fps = fps,
                    memory = memory
                )
            },
        );
        div()
            .absolute()
            .right(px(16.))
            .top(px(68.))
            .rounded_md()
            .px(px(10.))
            .py(px(4.))
            .bg(rgb(colors.page))
            .border_1()
            .border_color(rgb(colors.muted))
            .text_color(rgb(colors.ink))
            .text_size(px(12.))
            .child(text)
    }
}

pub(crate) async fn sample_process(executor: &BackgroundExecutor) -> (Instant, Option<u64>) {
    executor.timer(Duration::from_secs(1)).await;
    executor
        .spawn(async {
            let memory = sumi_application::diagnostics::process_memory_snapshot();
            (Instant::now(), memory.working_set_bytes)
        })
        .await
}
