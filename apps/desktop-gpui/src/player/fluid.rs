//! Full-player fluid background, with one in-flight raster job and one displayed frame.
use super::*;
use crate::preferences::FluidBackground;

mod raster;

#[derive(Clone, PartialEq)]
pub(super) struct Scene {
    pub viewport: Size<Pixels>,
    pub artwork: Option<Arc<RenderImage>>,
    pub options: FluidBackground,
}

#[derive(Default)]
pub(super) struct Fluid {
    scene: Option<Scene>,
    running: bool,
    generation: u64,
    displayed_generation: Option<u64>,
    clock: Option<Instant>,
    phase: f32,
    worker: Option<Task<()>>,
    image: Option<Arc<RenderImage>>,
}

impl Fluid {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| this.replace(None, cx)).detach();
        Self::default()
    }

    pub(super) fn configure(
        &mut self,
        scene: Option<Scene>,
        running: bool,
        spectrum: &Entity<spectrum::Spectrum>,
        cx: &mut Context<Self>,
    ) {
        if self.scene == scene && self.running == running {
            return;
        }
        if let (Some(last), Some(previous)) = (self.clock, &self.scene) {
            self.phase += last.elapsed().as_secs_f32() * previous.options.speed;
        }
        let scene_changed = self.scene != scene;
        if scene_changed || self.running && !running {
            let keep_frame = !scene_changed && self.displayed_generation == Some(self.generation);
            self.generation = self.generation.wrapping_add(1);
            if keep_frame {
                self.displayed_generation = Some(self.generation);
            }
        }
        self.clock = running.then(Instant::now);
        self.running = running;
        self.scene = scene;
        if self.scene.is_none() {
            if self.image.is_some() {
                self.replace(None, cx);
                cx.notify();
            }
            self.phase = 0.;
        }
        if self.worker.is_none() && self.scene.is_some() {
            self.animate(spectrum.downgrade(), cx);
        }
    }

    pub(super) fn invalidate_rendered_image(
        &mut self,
        spectrum: &Entity<spectrum::Spectrum>,
        cx: &mut Context<Self>,
    ) {
        self.generation = self.generation.wrapping_add(1);
        self.displayed_generation = None;
        self.replace(None, cx);
        if self.worker.is_none() && self.scene.is_some() {
            self.animate(spectrum.downgrade(), cx);
        }
        cx.notify();
    }

    fn animate(&mut self, spectrum: WeakEntity<spectrum::Spectrum>, cx: &mut Context<Self>) {
        self.worker = Some(cx.spawn(async move |this, cx| {
            let mut texture = raster::Texture::default();
            loop {
                let start = Instant::now();
                let Ok(Some((scene, generation, phase, interval))) = this.update(cx, |this, _| {
                    let scene = this.scene.as_ref()?;
                    if !this.running && this.displayed_generation == Some(this.generation) {
                        return None;
                    }
                    let phase = this.phase
                        + this.clock.map_or(0., |last| {
                            last.elapsed().as_secs_f32() * scene.options.speed
                        });
                    let interval = Duration::from_secs_f32(1. / scene.options.fps);
                    Some((scene.clone(), this.generation, phase, interval))
                }) else {
                    break;
                };
                let beat = spectrum
                    .read_with(cx, |signal, _| signal.bass())
                    .unwrap_or_default();
                let (image, next_texture) = cx
                    .background_executor()
                    .spawn(async move {
                        let image = texture.draw(&scene, phase, beat);
                        (image, texture)
                    })
                    .await;
                texture = next_texture;
                if this
                    .update(cx, |this, cx| {
                        if this.generation == generation {
                            this.displayed_generation = Some(generation);
                            this.replace(Some(image), cx);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    return;
                }
                cx.background_executor()
                    .timer(interval.saturating_sub(start.elapsed()))
                    .await;
            }
            let _ = this.update(cx, |this, _| this.worker = None);
        }));
    }

    fn replace(&mut self, image: Option<Arc<RenderImage>>, cx: &mut App) {
        if let Some(old) = std::mem::replace(&mut self.image, image) {
            cx.defer(move |cx| cx.drop_image(old, None));
        }
    }
}

impl Render for Fluid {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().children(
            self.image
                .as_ref()
                .map(|image| img(image.clone()).size_full().object_fit(ObjectFit::Fill)),
        )
    }
}
