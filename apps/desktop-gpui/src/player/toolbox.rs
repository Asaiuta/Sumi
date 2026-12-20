//! Owns mutually exclusive player tools and their synchronous focus handoff.
use super::{ab_loop, equalizer, fm, output_info, sleep_timer, speed};
use crate::service_adapter::Client;
use gpui_kit::*;
use std::sync::Arc;
use sumi_application::application::ncm::radio::FmOptions;

#[derive(Clone)]
pub(super) enum Tool {
    Output,
    Equalizer,
    Speed,
    AbLoop,
    SleepTimer,
    Fm(FmOptions),
}

pub(super) struct Toolbox {
    output: Entity<output_info::OutputDialog>,
    equalizer: Entity<equalizer::EqualizerDialog>,
    speed: Entity<speed::SpeedDialog>,
    ab_loop: Entity<ab_loop::AbLoopDialog>,
    sleep_timer: Entity<sleep_timer::SleepTimerDialog>,
    pub(super) fm: Entity<fm::FmDialog>,
}

impl Toolbox {
    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut App) -> Self {
        Self {
            output: cx.new(|cx| output_info::OutputDialog::new(client.clone(), window, cx)),
            equalizer: cx.new(|cx| equalizer::EqualizerDialog::new(client.clone(), window, cx)),
            speed: cx.new(|cx| speed::SpeedDialog::new(client.clone(), window, cx)),
            ab_loop: cx.new(|cx| ab_loop::AbLoopDialog::new(client.clone(), window, cx)),
            sleep_timer: cx.new(|cx| sleep_timer::SleepTimerDialog::new(client, window, cx)),
            fm: cx.new(|cx| fm::FmDialog::new(window, cx)),
        }
    }

    pub fn dismiss(&self, window: &mut Window, cx: &mut App) {
        self.fm.update(cx, |view, cx| view.dismiss(window, cx));
        self.speed.update(cx, |view, cx| view.dismiss(window, cx));
        self.output.update(cx, |view, cx| view.dismiss(window, cx));
        self.equalizer
            .update(cx, |view, cx| view.dismiss(window, cx));
        self.ab_loop.update(cx, |view, cx| view.dismiss(window, cx));
        self.sleep_timer
            .update(cx, |view, cx| view.dismiss(window, cx));
    }

    pub fn open(&self, tool: Tool, window: &mut Window, cx: &mut App) {
        // Dismiss restores the old opener before the destination captures focus.
        // No second active-tool flag can drift from a dialog's own close action.
        self.dismiss(window, cx);
        match tool {
            Tool::Output => self.output.update(cx, |view, cx| view.open(window, cx)),
            Tool::Equalizer => self.equalizer.update(cx, |view, cx| view.open(window, cx)),
            Tool::Speed => self.speed.update(cx, |view, cx| view.open(window, cx)),
            Tool::AbLoop => self.ab_loop.update(cx, |view, cx| view.open(window, cx)),
            Tool::SleepTimer => self
                .sleep_timer
                .update(cx, |view, cx| view.open(window, cx)),
            Tool::Fm(options) => self
                .fm
                .update(cx, |view, cx| view.open(options, window, cx)),
        }
    }

    pub fn elements(&self) -> [AnyElement; 6] {
        [
            self.output.clone().into_any_element(),
            self.equalizer.clone().into_any_element(),
            self.speed.clone().into_any_element(),
            self.ab_loop.clone().into_any_element(),
            self.sleep_timer.clone().into_any_element(),
            self.fm.clone().into_any_element(),
        ]
    }
}
