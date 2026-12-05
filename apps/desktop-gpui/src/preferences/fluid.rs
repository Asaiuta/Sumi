use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FluidRenderer {
    #[default]
    Mesh,
    Isolation,
    RotatingTexture,
}

impl FluidRenderer {
    pub const ALL: [Self; 3] = [Self::Mesh, Self::Isolation, Self::RotatingTexture];

    pub fn labels() -> [&'static str; 3] {
        [
            crate::tr!("settings.fluid_mesh"),
            crate::tr!("settings.fluid_isolation"),
            crate::tr!("settings.fluid_rotating_texture"),
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FluidBackground {
    pub renderer: FluidRenderer,
    pub speed: f32,
    pub scale: f32,
    pub fps: f32,
    pub freeze_on_pause: bool,
    pub beat: bool,
}

impl Default for FluidBackground {
    fn default() -> Self {
        Self {
            renderer: FluidRenderer::Mesh,
            speed: 4.,
            scale: 0.5,
            fps: 30.,
            freeze_on_pause: true,
            beat: false,
        }
    }
}

impl FluidBackground {
    pub const SPEED: [f32; 3] = [0.1, 10., 0.1];
    pub const SCALE: [f32; 3] = [0.5, 2., 0.1];
    pub const FPS: [f32; 3] = [24., 120., 2.];

    pub fn normalize(&mut self) {
        fn bounded(value: f32, [min, max, step]: [f32; 3], fallback: f32) -> f32 {
            if value.is_finite() {
                let value = value.clamp(min, max);
                (min + ((value - min) / step).round() * step).clamp(min, max)
            } else {
                fallback
            }
        }
        let defaults = Self::default();
        self.speed = bounded(self.speed, Self::SPEED, defaults.speed);
        self.scale = bounded(self.scale, Self::SCALE, defaults.scale);
        self.fps = bounded(self.fps, Self::FPS, defaults.fps);
    }
}
