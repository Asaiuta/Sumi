use gpui_kit::{
    App, BlurredImage, Context, Corners, DevicePixels, Entity, Global, ImageEffect, IntoElement,
    ObjectFit, ParentElement, Render, RenderImage, Styled, Subscription, Task, Window, canvas, div,
    px, size,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

const MAX_ENCODED_BYTES: u64 = 16 * 1024 * 1024;
const MAX_RASTER_EDGE: u32 = 2048;
const PREVIEW_DECODE_EDGE: u32 = 256;
const PREVIEW_WIDTH: u32 = 96;
const PREVIEW_HEIGHT: u32 = 56;
const WALLPAPER_DIRECTORY: &str = "wallpaper";
const WALLPAPER_FILE: &str = "background.png";

static NEXT_STAGING_FILE: AtomicU64 = AtomicU64::new(0);

pub struct Handle(pub Entity<Wallpaper>);
impl Global for Handle {}

pub struct Wallpaper {
    source: Option<Arc<RenderImage>>,
    preview: Option<Arc<RenderImage>>,
    color: Option<u32>,
    loaded_path: Option<PathBuf>,
    rendered: Option<Arc<RenderImage>>,
    effect_key: Option<EffectKey>,
    picker: Option<Task<()>>,
    import: Option<Task<()>>,
    load: Option<Task<()>>,
    remove: Option<Task<()>>,
    import_generation: Arc<AtomicU64>,
    load_generation: Arc<AtomicU64>,
    file_gate: Arc<Mutex<()>>,
    appearance_style: crate::preferences::AppearanceStyle,
    preference_path: Option<PathBuf>,
    _preferences: Subscription,
    _visibility: Vec<Subscription>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EffectKey {
    image_id: usize,
    width: u32,
    height: u32,
    blur_bits: u32,
    scale_bits: u32,
}

struct LoadedImage {
    source: Option<Arc<RenderImage>>,
    preview: Arc<RenderImage>,
    color: u32,
}

struct StagedImport {
    loaded: LoadedImage,
    staged_path: PathBuf,
    managed_path: PathBuf,
}

#[derive(Debug)]
enum ImportFailure {
    TooLarge,
    InvalidImage(anyhow::Error),
    Failed(anyhow::Error),
    Stale,
}

impl Wallpaper {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let preferences = cx.global::<crate::preferences::Preferences>();
        let appearance_style = preferences.appearance_style;
        let preference_path = preferences.image_background.path.clone();
        let mut this = Self {
            source: None,
            preview: None,
            color: None,
            loaded_path: None,
            rendered: None,
            effect_key: None,
            picker: None,
            import: None,
            load: None,
            remove: None,
            import_generation: Arc::new(AtomicU64::new(0)),
            load_generation: Arc::new(AtomicU64::new(0)),
            file_gate: Arc::new(Mutex::new(())),
            appearance_style,
            preference_path: preference_path.clone(),
            _preferences: crate::preferences::observe(
                crate::preferences::Scope::Wallpaper,
                cx,
                |this, cx| this.preferences_changed(cx),
            ),
            _visibility: crate::visibility::observe(window, cx, |this, visible, cx| {
                if !visible {
                    this.release_rendered(cx);
                } else if this.needs_source() {
                    cx.notify();
                }
            }),
        };

        cx.on_release(|this, cx| {
            this.invalidate_import();
            this.invalidate_load();
            this.picker = None;
            this.import = None;
            this.load = None;
            this.remove = None;
            this.clear_images(cx);
            crate::theme::update_wallpaper(None, cx);
        })
        .detach();

        if let Some(path) = preference_path {
            let include_source = this.needs_source();
            this.start_load(path, include_source, false, cx);
        } else {
            crate::theme::update_wallpaper(None, cx);
        }
        this
    }

    pub fn pick(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let generation = self.invalidate_import();
        let prompt = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        self.picker = Some(cx.spawn(async move |this, cx| {
            let result = prompt.await;
            let _ = this.update(cx, |this, cx| {
                this.picker = None;
                if !is_current(&this.import_generation, generation) {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(Ok(Some(mut paths))) => {
                        if let Some(path) = paths.pop() {
                            this.start_import(path, generation, cx);
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => {
                        log::warn!("Cannot choose wallpaper image: {error}");
                        show_import_failure(ImportFailure::Failed(error), cx);
                    }
                    Err(error) => {
                        log::warn!("Wallpaper picker was interrupted: {error}");
                        show_import_failure(ImportFailure::Failed(error.into()), cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.invalidate_import();
        self.invalidate_load();
        self.load = None;
        self.preference_path = None;
        self.clear_images(cx);
        crate::theme::update_wallpaper(None, cx);
        if cx
            .global::<crate::preferences::Preferences>()
            .image_background
            .path
            .is_some()
        {
            crate::preferences::change(cx, |preferences| {
                preferences.image_background.path = None;
            });
        }
        self.remove_managed_file(cx);
        cx.notify();
    }

    pub fn busy(&self) -> bool {
        self.picker.is_some() || self.import.is_some()
    }

    pub fn preview(&self) -> Option<Arc<RenderImage>> {
        self.preview.clone()
    }

    pub fn ready(&self) -> bool {
        self.source.is_some()
    }

    fn needs_source(&self) -> bool {
        self.appearance_style == crate::preferences::AppearanceStyle::Image
    }

    fn start_import(&mut self, source_path: PathBuf, generation: u64, cx: &mut Context<Self>) {
        let import_generation = self.import_generation.clone();
        let file_gate = self.file_gate.clone();
        let work = cx.background_executor().spawn(async move {
            stage_import(&source_path, generation, &import_generation, &file_gate)
        });
        self.import = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.import = None;
                if !is_current(&this.import_generation, generation) {
                    if let Ok(staged) = result {
                        remove_staged_file(staged.staged_path, cx);
                    }
                    cx.notify();
                    return;
                }
                match result {
                    Ok(staged) => this.finish_import(staged, generation, cx),
                    Err(ImportFailure::Stale) => {}
                    Err(error) => show_import_failure(error, cx),
                }
                cx.notify();
            });
        }));
    }

    fn finish_import(&mut self, staged: StagedImport, generation: u64, cx: &mut Context<Self>) {
        let commit = {
            let _gate = lock(&self.file_gate);
            if !is_current(&self.import_generation, generation) {
                false
            } else {
                match replace_staged_file(&staged.staged_path, &staged.managed_path) {
                    Ok(()) => true,
                    Err(error) => {
                        log::warn!("Cannot replace managed wallpaper: {error}");
                        false
                    }
                }
            }
        };
        if !commit {
            remove_staged_file(staged.staged_path, cx);
            if is_current(&self.import_generation, generation) {
                show_import_failure(
                    ImportFailure::Failed(anyhow::anyhow!("Atomic wallpaper replace failed")),
                    cx,
                );
            }
            return;
        }

        let path = staged.managed_path.clone();
        self.install_loaded(staged.loaded, path.clone(), cx);
        self.preference_path = Some(path.clone());
        crate::preferences::change(cx, |preferences| {
            preferences.image_background.path = Some(path);
        });
        cx.notify();
    }

    fn start_load(
        &mut self,
        path: PathBuf,
        include_source: bool,
        keep_preview: bool,
        cx: &mut Context<Self>,
    ) {
        if !keep_preview {
            self.clear_images(cx);
            crate::theme::update_wallpaper(None, cx);
        }
        let generation = self
            .load_generation
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        let expected_path = path.clone();
        let load_path = path;
        let work = cx
            .background_executor()
            .spawn(async move { load_image(&load_path, include_source) });
        self.load = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.load = None;
                if !is_current(&this.load_generation, generation)
                    || this.preference_path.as_ref() != Some(&expected_path)
                {
                    if let Ok(loaded) = result {
                        for image in [loaded.source, Some(loaded.preview)].into_iter().flatten() {
                            cx.defer(move |cx| cx.drop_image(image, None));
                        }
                    }
                    cx.notify();
                    return;
                }
                match result {
                    Ok(loaded) => this.install_loaded(loaded, expected_path, cx),
                    Err(error) => {
                        log::warn!("Cannot load wallpaper image: {error:?}");
                        crate::theme::update_wallpaper(None, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn preferences_changed(&mut self, cx: &mut Context<Self>) {
        let preferences = cx.global::<crate::preferences::Preferences>();
        let style = preferences.appearance_style;
        let path = preferences.image_background.path.clone();
        let style_changed = style != self.appearance_style;
        let path_changed = path != self.preference_path;
        self.appearance_style = style;

        if style_changed {
            self.invalidate_import();
        }
        if path_changed {
            self.invalidate_import();
            self.preference_path = path.clone();
            if path.is_none() || self.loaded_path != path {
                self.invalidate_load();
                self.load = None;
                self.clear_images(cx);
                crate::theme::update_wallpaper(None, cx);
                match path {
                    Some(path) => {
                        let include_source = self.needs_source();
                        self.start_load(path, include_source, false, cx);
                    }
                    None => self.remove_managed_file(cx),
                }
            }
        } else if style_changed {
            if self.needs_source() {
                crate::theme::update_wallpaper(self.color, cx);
                if self.source.is_none()
                    && self.load.is_none()
                    && let Some(path) = self.preference_path.clone()
                {
                    self.start_load(path, true, true, cx);
                }
            } else {
                if self.preview.is_some() {
                    self.invalidate_load();
                    self.load = None;
                }
                self.release_source(cx);
                crate::theme::update_wallpaper(None, cx);
            }
        }

        cx.notify();
    }

    fn install_loaded(&mut self, loaded: LoadedImage, path: PathBuf, cx: &mut Context<Self>) {
        self.clear_images(cx);
        if self.needs_source() {
            self.source = loaded.source;
        } else if let Some(image) = loaded.source {
            cx.defer(move |cx| cx.drop_image(image, None));
        }
        self.preview = Some(loaded.preview);
        self.color = Some(loaded.color);
        self.loaded_path = Some(path);
        self.effect_key = None;
        let active_color = self.needs_source().then_some(loaded.color);
        crate::theme::update_wallpaper(active_color, cx);
    }

    fn release_source(&mut self, cx: &mut Context<Self>) {
        if let Some(image) = self.source.take() {
            cx.defer(move |cx| cx.drop_image(image, None));
        }
        self.release_rendered(cx);
    }

    fn clear_images(&mut self, cx: &mut App) {
        for image in [
            self.source.take(),
            self.preview.take(),
            self.rendered.take(),
        ]
        .into_iter()
        .flatten()
        {
            cx.defer(move |cx| cx.drop_image(image, None));
        }
        self.loaded_path = None;
        self.color = None;
        self.effect_key = None;
    }

    fn remove_managed_file(&mut self, cx: &mut Context<Self>) {
        let generation = self.import_generation.load(Ordering::Acquire);
        let import_generation = self.import_generation.clone();
        let file_gate = self.file_gate.clone();
        let work = cx.background_executor().spawn(async move {
            if !is_current(&import_generation, generation) {
                return;
            }
            let managed_path = match managed_path() {
                Ok(path) => path,
                Err(error) => {
                    log::warn!("Cannot locate managed wallpaper file: {error}");
                    return;
                }
            };
            let _gate = lock(&file_gate);
            if !is_current(&import_generation, generation) {
                return;
            }
            match fs::remove_file(managed_path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => log::warn!("Cannot remove managed wallpaper: {error}"),
            }
        });
        self.remove = Some(cx.spawn(async move |this, cx| {
            work.await;
            let _ = this.update(cx, |this, cx| {
                this.remove = None;
                cx.notify();
            });
        }));
    }

    fn invalidate_import(&self) -> u64 {
        let _gate = lock(&self.file_gate);
        self.import_generation
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1)
    }

    fn invalidate_load(&self) {
        self.load_generation.fetch_add(1, Ordering::AcqRel);
    }

    fn release_rendered(&mut self, cx: &mut Context<Self>) {
        if let Some(image) = self.rendered.take() {
            cx.defer(move |cx| cx.drop_image(image, None));
        }
        self.effect_key = None;
    }

    fn rendered_image(
        &mut self,
        width: u32,
        height: u32,
        blur: f32,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        let source = self.source.as_ref()?.clone();
        let (width, height) = effect_size(width, height)?;
        let key = EffectKey {
            image_id: source.id.0,
            width,
            height,
            blur_bits: blur.to_bits(),
            scale_bits: scale.to_bits(),
        };
        if self.effect_key == Some(key) {
            return self.rendered.clone().or(Some(source));
        }

        self.release_rendered(cx);
        self.effect_key = Some(key);
        let blur = blur.clamp(0., 128.);
        let scale = safe_scale(scale);
        let effect = ImageEffect::Blur(BlurredImage {
            source,
            size: size(DevicePixels(width as i32), DevicePixels(height as i32)),
            sigma: blur,
            source_scale: scale,
            saturation: 1.,
            background: [0.; 3],
        });
        match RenderImage::with_effect(effect) {
            Ok(image) => {
                let image = Arc::new(image);
                self.rendered = Some(image.clone());
                Some(image)
            }
            Err(error) => {
                log::warn!("Cannot create wallpaper image effect: {error}");
                self.source.clone()
            }
        }
    }
}

impl Render for Wallpaper {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let preferences = cx.global::<crate::preferences::Preferences>();
        let image_style =
            preferences.appearance_style == crate::preferences::AppearanceStyle::Image;
        let options = preferences.image_background.clone();
        if !image_style || !self.ready() {
            self.release_rendered(cx);
            return div().absolute().inset_0();
        }

        let requested_scale = window.scale_factor();
        let scale_factor = if requested_scale.is_finite() && requested_scale > 0. {
            requested_scale
        } else {
            1.
        };
        let bounds = window.bounds();
        let width = (f32::from(bounds.size.width) * scale_factor)
            .round()
            .max(1.) as u32;
        let height = (f32::from(bounds.size.height) * scale_factor)
            .round()
            .max(1.) as u32;
        let image = self
            .rendered_image(
                width,
                height,
                safe_sigma(options.blur, scale_factor),
                safe_scale(options.scale),
                cx,
            )
            .or_else(|| self.source.clone());
        let Some(image) = image else {
            return div().absolute().inset_0();
        };
        let dim = safe_dim(options.dim);
        div()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .child(
                canvas(
                    move |_, _, _| image.clone(),
                    |bounds, image, window, _| {
                        let image_bounds = ObjectFit::Cover.get_bounds(bounds, image.size(0));
                        if let Err(error) = window.paint_image(
                            bounds,
                            image_bounds,
                            Corners::all(px(0.)),
                            image,
                            0,
                            false,
                        ) {
                            log::warn!("Cannot paint wallpaper image: {error}");
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(crate::controls::tint(crate::theme::tokens::BLACK, dim)),
            )
    }
}

fn stage_import(
    source_path: &Path,
    generation: u64,
    import_generation: &AtomicU64,
    file_gate: &Mutex<()>,
) -> Result<StagedImport, ImportFailure> {
    if !is_current(import_generation, generation) {
        return Err(ImportFailure::Stale);
    }
    let encoded = read_bounded(source_path)?;
    let loaded = decode_image(&encoded, true)?;
    if !is_current(import_generation, generation) {
        return Err(ImportFailure::Stale);
    }
    let managed_path = managed_path().map_err(ImportFailure::Failed)?;
    let staged_path = stage_file(&managed_path, &encoded).map_err(ImportFailure::Failed)?;
    if !is_current(import_generation, generation) {
        let _gate = lock(file_gate);
        let _ = fs::remove_file(&staged_path);
        return Err(ImportFailure::Stale);
    }
    Ok(StagedImport {
        loaded,
        staged_path,
        managed_path,
    })
}

fn load_image(path: &Path, include_source: bool) -> Result<LoadedImage, ImportFailure> {
    let bytes = read_bounded(path)?;
    decode_image(&bytes, include_source)
}

fn decode_image(bytes: &[u8], include_source: bool) -> Result<LoadedImage, ImportFailure> {
    let edge = if include_source {
        MAX_RASTER_EDGE
    } else {
        PREVIEW_DECODE_EDGE
    };
    let pixels = crate::image_decode::decode(bytes, edge).map_err(ImportFailure::InvalidImage)?;
    let color =
        crate::palette::from_pixels(&pixels).unwrap_or(crate::theme::tokens::DEFAULT_PRIMARY);
    let preview = preview_pixels(&pixels);
    let source = include_source.then(|| crate::image_decode::render_image(pixels));
    Ok(LoadedImage {
        source,
        preview: crate::image_decode::render_image(preview),
        color,
    })
}

fn read_bounded(path: &Path) -> Result<Vec<u8>, ImportFailure> {
    let file = File::open(path).map_err(|error| ImportFailure::Failed(error.into()))?;
    let size = file
        .metadata()
        .map_err(|error| ImportFailure::Failed(error.into()))?
        .len();
    if !encoded_size_allowed(size) {
        return Err(ImportFailure::TooLarge);
    }
    let mut bytes = Vec::with_capacity(size.min(MAX_ENCODED_BYTES) as usize);
    file.take(MAX_ENCODED_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| ImportFailure::Failed(error.into()))?;
    if !encoded_size_allowed(bytes.len() as u64) {
        return Err(ImportFailure::TooLarge);
    }
    Ok(bytes)
}

fn stage_file(managed_path: &Path, bytes: &[u8]) -> anyhow::Result<PathBuf> {
    let directory = managed_path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Managed wallpaper path has no parent"))?;
    fs::create_dir_all(directory)?;
    let mut last_error = None;
    for _ in 0..16 {
        let id = NEXT_STAGING_FILE.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!(".{WALLPAPER_FILE}.{}.{id}.tmp", std::process::id()));
        let file = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                last_error = Some(error);
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        return write_staging_file(file, path, bytes);
    }
    Err(last_error
        .unwrap_or_else(|| std::io::Error::other("Unable to allocate wallpaper staging file"))
        .into())
}

#[cfg(windows)]
fn replace_staged_file(staged_path: &Path, managed_path: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        },
        core::PCWSTR,
    };

    let staged: Vec<u16> = staged_path.as_os_str().encode_wide().chain([0]).collect();
    let managed: Vec<u16> = managed_path.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        MoveFileExW(
            PCWSTR(staged.as_ptr()),
            PCWSTR(managed.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|error| std::io::Error::from_raw_os_error(error.code().0))
}

#[cfg(not(windows))]
fn replace_staged_file(staged_path: &Path, managed_path: &Path) -> std::io::Result<()> {
    fs::rename(staged_path, managed_path)
}

fn write_staging_file(mut file: File, path: PathBuf, bytes: &[u8]) -> anyhow::Result<PathBuf> {
    if let Err(error) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        let _ = fs::remove_file(&path);
        return Err(error.into());
    }
    Ok(path)
}

fn managed_path() -> anyhow::Result<PathBuf> {
    Ok(crate::runtime::data_directory()?
        .join(WALLPAPER_DIRECTORY)
        .join(WALLPAPER_FILE))
}

fn remove_staged_file(path: PathBuf, cx: &mut Context<Wallpaper>) {
    let work = cx.background_executor().spawn(async move {
        let _ = fs::remove_file(path);
    });
    work.detach();
}

fn show_import_failure(error: ImportFailure, cx: &mut Context<Wallpaper>) {
    match error {
        ImportFailure::TooLarge => {
            crate::feedback::show(crate::tr!("settings.wallpaper_file_too_large"), true, cx)
        }
        ImportFailure::InvalidImage(error) => {
            log::warn!("Invalid wallpaper image: {error:#}");
            crate::feedback::show(crate::tr!("settings.wallpaper_invalid_image"), true, cx)
        }
        ImportFailure::Failed(error) => {
            log::warn!("Wallpaper import failed: {error:#}");
            crate::feedback::show(crate::tr!("settings.wallpaper_import_failed"), true, cx)
        }
        ImportFailure::Stale => {}
    }
}

fn preview_pixels(pixels: &image::RgbaImage) -> image::RgbaImage {
    let scale = (f64::from(PREVIEW_WIDTH) / f64::from(pixels.width()))
        .min(f64::from(PREVIEW_HEIGHT) / f64::from(pixels.height()))
        .min(1.);
    let width = (f64::from(pixels.width()) * scale).round().max(1.) as u32;
    let height = (f64::from(pixels.height()) * scale).round().max(1.) as u32;
    image::imageops::thumbnail(pixels, width, height)
}

fn effect_size(width: u32, height: u32) -> Option<(u32, u32)> {
    if width == 0 || height == 0 {
        return None;
    }
    let factor = (MAX_RASTER_EDGE as f64 / f64::from(width.max(height))).min(1.);
    Some((
        (f64::from(width) * factor).round().max(1.) as u32,
        (f64::from(height) * factor).round().max(1.) as u32,
    ))
}

fn encoded_size_allowed(bytes: u64) -> bool {
    bytes <= MAX_ENCODED_BYTES
}

fn safe_blur(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0., 80.)
    } else {
        0.
    }
}

fn safe_sigma(css_blur: f32, scale_factor: f32) -> f32 {
    let scale_factor = if scale_factor.is_finite() && scale_factor > 0. {
        scale_factor
    } else {
        1.
    };
    (safe_blur(css_blur) * scale_factor).clamp(0., 128.)
}

fn safe_scale(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(1., 2.)
    } else {
        1.
    }
}

fn safe_dim(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0., 1.)
    } else {
        0.
    }
}

fn is_current(generation: &AtomicU64, expected: u64) -> bool {
    generation.load(Ordering::Acquire) == expected
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_import_limit_is_inclusive_and_bounded() {
        assert!(encoded_size_allowed(MAX_ENCODED_BYTES));
        assert!(!encoded_size_allowed(MAX_ENCODED_BYTES + 1));
        assert!(!encoded_size_allowed(u64::MAX));
    }

    #[test]
    fn gpu_effect_dimensions_keep_aspect_and_never_exceed_2048() {
        assert_eq!(effect_size(2560, 1440), Some((2048, 1152)));
        assert_eq!(effect_size(640, 480), Some((640, 480)));
        assert_eq!(effect_size(1, 4096), Some((1, 2048)));
        assert_eq!(effect_size(0, 800), None);
    }

    #[test]
    fn preview_is_a_bounded_landscape_thumbnail_of_the_decoded_pixels() {
        let source = image::RgbaImage::from_pixel(2048, 1024, image::Rgba([12, 34, 56, 255]));
        let pixels = preview_pixels(&source);
        assert_eq!((pixels.width(), pixels.height()), (96, 48));
        assert_eq!(pixels.get_pixel(0, 0).0, [12, 34, 56, 255]);
        let image = crate::image_decode::render_image(pixels);
        assert_eq!((image.size(0).width.0, image.size(0).height.0), (96, 48));
        assert_eq!(&image.as_bytes(0).unwrap()[..4], &[56, 34, 12, 255]);
    }

    #[test]
    fn blur_sigma_scales_from_css_pixels_and_obeys_gpu_limit() {
        assert_eq!(safe_sigma(40., 1.), 40.);
        assert_eq!(safe_sigma(40., 1.5), 60.);
        assert_eq!(safe_sigma(80., 2.), 128.);
        assert_eq!(safe_sigma(f32::NAN, 2.), 0.);
    }

    #[test]
    fn expired_import_generation_cannot_publish() {
        let generation = AtomicU64::new(7);
        assert!(is_current(&generation, 7));
        generation.store(8, Ordering::Release);
        assert!(!is_current(&generation, 7));
    }

    #[test]
    fn staged_image_replaces_an_existing_managed_file() {
        let directory = std::env::temp_dir().join(format!(
            "sumi-wallpaper-replace-{}-{}",
            std::process::id(),
            NEXT_STAGING_FILE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&directory).unwrap();
        let managed = directory.join(WALLPAPER_FILE);
        let staged = directory.join("replacement.tmp");
        fs::write(&managed, b"old image").unwrap();
        fs::write(&staged, b"new image").unwrap();

        replace_staged_file(&staged, &managed).unwrap();

        assert_eq!(fs::read(&managed).unwrap(), b"new image");
        assert!(!staged.exists());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn preview_only_decode_skips_full_source_raster_while_preserving_preview_and_color() {
        let pixels = image::RgbaImage::from_pixel(1024, 512, image::Rgba([24, 90, 180, 255]));
        let mut encoded = std::io::Cursor::new(Vec::new());
        pixels
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();

        let preview_only = decode_image(encoded.get_ref(), false).unwrap();
        assert!(preview_only.source.is_none());
        assert_eq!(preview_only.preview.size(0).width.0, 96);
        assert_eq!(preview_only.preview.size(0).height.0, 48);

        let full = decode_image(encoded.get_ref(), true).unwrap();
        assert_eq!(
            full.source.as_ref().map(|img| img.size(0).width.0),
            Some(1024)
        );
        assert_eq!(preview_only.color, full.color);
    }
}
