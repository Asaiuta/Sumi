//! Bounded DWM cover previews owned by the main window's native message loop.
use std::{cell::RefCell, ffi::c_void, ptr, slice};

use anyhow::{Result, bail, ensure};
use image::RgbaImage;
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::{
        Dwm::{
            DWMWA_FORCE_ICONIC_REPRESENTATION, DWMWA_HAS_ICONIC_BITMAP, DwmInvalidateIconicBitmaps,
            DwmSetIconicLivePreviewBitmap, DwmSetIconicThumbnail, DwmSetWindowAttribute,
        },
        Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, DIB_RGB_COLORS, DeleteObject,
            HBITMAP,
        },
    },
};
use windows_sys::core::BOOL;

pub(super) const MAX_EDGE: u32 = 640;
pub(super) use windows_sys::Win32::UI::WindowsAndMessaging::{
    WM_DWMSENDICONICLIVEPREVIEWBITMAP, WM_DWMSENDICONICTHUMBNAIL,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Key {
    media_id: String,
    revision: u64,
}

impl Key {
    pub fn current(
        playback: &crate::service_adapter::state::Playback,
        artwork: &crate::service_adapter::Artwork,
    ) -> Option<Self> {
        let media_id = playback.media_id.as_ref()?;
        (artwork.media_id.as_ref() == Some(media_id) && !artwork.bytes.is_empty()).then(|| Self {
            media_id: media_id.clone(),
            revision: artwork.revision,
        })
    }
}

struct Bitmap(HBITMAP);

impl Bitmap {
    fn new(pixels: &RgbaImage) -> Result<Self> {
        let (width, height) = pixels.dimensions();
        ensure!(
            width > 0 && height > 0 && width <= MAX_EDGE && height <= MAX_EDGE,
            "taskbar cover preview exceeds its pixel bound"
        );
        let byte_len = pixels.as_raw().len();
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: byte_len as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = ptr::null_mut();
        let handle = unsafe {
            CreateDIBSection(
                ptr::null_mut(),
                &info,
                DIB_RGB_COLORS,
                &mut bits,
                ptr::null_mut(),
                0,
            )
        };
        if handle.is_null() || bits.is_null() {
            if !handle.is_null() {
                unsafe {
                    let _ = DeleteObject(handle.cast());
                }
            }
            bail!("CreateDIBSection failed");
        }
        // SAFETY: CreateDIBSection returned a writable 32-bit DIB sized from the
        // checked image dimensions above; the slice stays within its allocation.
        let destination = unsafe { slice::from_raw_parts_mut(bits.cast::<u8>(), byte_len) };
        let (source_pixels, _) = pixels.as_raw().as_chunks::<4>();
        let (target_pixels, _) = destination.as_chunks_mut::<4>();
        for (source, target) in source_pixels.iter().zip(target_pixels.iter_mut()) {
            target.copy_from_slice(&premultiplied_bgra([
                source[0], source[1], source[2], source[3],
            ]));
        }
        Ok(Self(handle))
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.0.cast());
        }
    }
}

#[derive(Default)]
pub(super) struct Cache {
    pixels: Option<RgbaImage>,
    live: Option<Bitmap>,
    thumbnail: Option<((u16, u16), Bitmap)>,
}

impl Cache {
    // The native owner validates request identity before publishing. The callback
    // cache owns only the accepted pixels and lazily materialized DWM bitmaps.
    pub fn set_image(&mut self, pixels: Option<RgbaImage>) -> Result<()> {
        *self = Self::default();
        if let Some(pixels) = pixels {
            let (width, height) = pixels.dimensions();
            ensure!(
                width > 0 && height > 0 && width <= MAX_EDGE && height <= MAX_EDGE,
                "taskbar cover preview exceeds its pixel bound"
            );
            self.pixels = Some(pixels);
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn cached_thumbnail_size(&self) -> Option<(u16, u16)> {
        self.thumbnail.as_ref().map(|(size, _)| *size)
    }

    pub fn live_bitmap(&mut self) -> Option<HBITMAP> {
        if self.live.is_none() {
            self.live = Some(Bitmap::new(self.pixels.as_ref()?).ok()?);
        }
        self.live.as_ref().map(|bitmap| bitmap.0)
    }

    pub fn thumbnail_bitmap(&mut self, max_width: u16, max_height: u16) -> Option<HBITMAP> {
        let width = u32::from(max_width).min(MAX_EDGE);
        let height = u32::from(max_height).min(MAX_EDGE);
        if width == 0 || height == 0 {
            return None;
        }
        let requested = (width as u16, height as u16);
        if let Some(((cached_width, cached_height), bitmap)) = &self.thumbnail
            && *cached_width == requested.0
            && *cached_height == requested.1
        {
            return Some(bitmap.0);
        }
        let source = self.pixels.as_ref()?;
        let pixels = image::imageops::thumbnail(source, width, height);
        let bitmap = Bitmap::new(&pixels).ok()?;
        let handle = bitmap.0;
        self.thumbnail = Some((requested, bitmap));
        Some(handle)
    }
}

pub(super) fn set_window_preview(hwnd: HWND, enabled: bool) -> Result<()> {
    let enabled: BOOL = if enabled { 1 } else { 0 };
    let size = size_of::<BOOL>() as u32;
    let force = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_FORCE_ICONIC_REPRESENTATION as u32,
            (&enabled as *const BOOL).cast(),
            size,
        )
    };
    let bitmap = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_HAS_ICONIC_BITMAP as u32,
            (&enabled as *const BOOL).cast(),
            size,
        )
    };
    ensure!(
        force >= 0,
        "DwmSetWindowAttribute(force iconic) failed: {force:#x}"
    );
    ensure!(
        bitmap >= 0,
        "DwmSetWindowAttribute(iconic bitmap) failed: {bitmap:#x}"
    );
    invalidate_iconic_bitmaps(hwnd)
}

pub(super) fn invalidate_iconic_bitmaps(hwnd: HWND) -> Result<()> {
    let invalidated = unsafe { DwmInvalidateIconicBitmaps(hwnd) };
    ensure!(
        invalidated >= 0,
        "DwmInvalidateIconicBitmaps failed: {invalidated:#x}"
    );
    Ok(())
}

pub(super) fn send_iconic_message(
    hwnd: HWND,
    message: u32,
    lparam: isize,
    cache: &RefCell<Cache>,
) -> bool {
    let bitmap = {
        let mut cache = cache.borrow_mut();
        match message {
            WM_DWMSENDICONICTHUMBNAIL => {
                let width = (lparam >> 16) as u16;
                let height = lparam as u16;
                cache.thumbnail_bitmap(width, height)
            }
            WM_DWMSENDICONICLIVEPREVIEWBITMAP => cache.live_bitmap(),
            _ => return false,
        }
    };
    let Some(bitmap) = bitmap else {
        return false;
    };
    let result = match message {
        WM_DWMSENDICONICTHUMBNAIL => unsafe { DwmSetIconicThumbnail(hwnd, bitmap, 0) },
        WM_DWMSENDICONICLIVEPREVIEWBITMAP => unsafe {
            DwmSetIconicLivePreviewBitmap(hwnd, bitmap, ptr::null(), 0)
        },
        _ => return false,
    };
    result >= 0
}

fn premultiplied_bgra(rgba: [u8; 4]) -> [u8; 4] {
    let alpha = u16::from(rgba[3]);
    [
        (u16::from(rgba[2]) * alpha / 255) as u8,
        (u16::from(rgba[1]) * alpha / 255) as u8,
        (u16::from(rgba[0]) * alpha / 255) as u8,
        rgba[3],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn preview_key_requires_current_track_artwork() {
        let playback = crate::service_adapter::state::Playback {
            media_id: Some("track-a".into()),
            ..Default::default()
        };
        let artwork = crate::service_adapter::Artwork {
            media_id: Some("track-a".into()),
            bytes: Arc::from([1]),
            revision: 7,
            ..Default::default()
        };
        assert_eq!(Key::current(&playback, &artwork).unwrap().revision, 7);
        let stale = crate::service_adapter::Artwork {
            media_id: Some("track-b".into()),
            ..artwork.clone()
        };
        assert!(Key::current(&playback, &stale).is_none());
        let empty = crate::service_adapter::Artwork {
            bytes: Arc::from([]),
            ..artwork
        };
        assert!(Key::current(&playback, &empty).is_none());
    }

    #[test]
    fn bitmap_channel_order_and_alpha_are_premultiplied() {
        assert_eq!(premultiplied_bgra([200, 100, 50, 128]), [25, 50, 100, 128]);
        assert_eq!(premultiplied_bgra([255, 128, 1, 0]), [0, 0, 0, 0]);
        assert_eq!(premultiplied_bgra([255, 128, 1, 255]), [1, 128, 255, 255]);
    }

    #[test]
    fn cache_lazily_materializes_and_releases_both_bitmap_sizes() {
        let mut cache = Cache::default();
        cache
            .set_image(Some(RgbaImage::from_pixel(
                2,
                1,
                image::Rgba([1, 2, 3, 255]),
            )))
            .unwrap();
        assert!(cache.live.is_none());
        assert!(cache.thumbnail.is_none());
        assert!(cache.thumbnail_bitmap(1, 1).is_some());
        assert!(
            cache.live.is_none(),
            "a thumbnail does not allocate a live bitmap"
        );
        assert!(cache.live_bitmap().is_some());
        cache.set_image(Some(RgbaImage::new(1, 2))).unwrap();
        assert!(cache.live.is_none());
        assert!(cache.thumbnail.is_none());
        cache.set_image(None).unwrap();
        assert!(cache.live_bitmap().is_none());
        assert!(cache.thumbnail_bitmap(1, 1).is_none());
        assert!(
            cache
                .set_image(Some(RgbaImage::new(MAX_EDGE + 1, 1)))
                .is_err()
        );
        assert!(cache.pixels.is_none());
    }
}
