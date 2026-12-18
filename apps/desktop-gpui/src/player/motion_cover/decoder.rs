//! A silent Media Foundation source reader confined to one COM apartment.
use anyhow::{Result, anyhow, ensure};
use gpui_kit::RenderImage;
use std::{sync::Arc, time::Duration};
use windows::Win32::{Media::MediaFoundation::*, System::Com::*, UI::Shell::SHCreateMemStream};

const MAX_OUTPUT_EDGE: u32 = 768;

pub struct Frame {
    pub pixels: Arc<RenderImage>,
    pub duration: Duration,
}

/// Dropped after the reader and samples on the same decoder thread.
pub struct Foundation;
impl Foundation {
    pub fn start() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            if let Err(error) = MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) {
                CoUninitialize();
                return Err(error.into());
            }
        }
        Ok(Self)
    }
}
impl Drop for Foundation {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

pub struct Decoder {
    reader: IMFSourceReader,
    width: u32,
    height: u32,
    output_width: u32,
    output_height: u32,
    stride: i32,
}
const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
fn dimensions(format: &IMFMediaType) -> Result<(u32, u32)> {
    let packed = unsafe { format.GetUINT64(&MF_MT_FRAME_SIZE)? };
    let (w, h) = ((packed >> 32) as u32, packed as u32);
    ensure!(
        (1..=2048).contains(&w) && (1..=2048).contains(&h),
        "Unsupported motion cover dimensions {w}x{h}"
    );
    Ok((w, h))
}
impl Decoder {
    pub fn open(clip: &[u8]) -> Result<Self> {
        ensure!(
            clip.len() <= sumi_application::application::assets::motion::MAX_CLIP_BYTES
                && clip.get(4..8) == Some(b"ftyp"),
            "Invalid motion cover container"
        );
        unsafe {
            let stream = SHCreateMemStream(Some(clip))
                .ok_or_else(|| anyhow!("Cannot allocate motion cover stream"))?;
            let bytes = MFCreateMFByteStreamOnStream(&stream)?;
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 1)?;
            let attributes =
                attributes.ok_or_else(|| anyhow!("Missing source reader attributes"))?;
            attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
            let reader = MFCreateSourceReaderFromByteStream(&bytes, &attributes)?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(VIDEO, true)?;
            dimensions(&reader.GetNativeMediaType(VIDEO, 0)?)?;
            let format = MFCreateMediaType()?;
            format.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            format.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            reader.SetCurrentMediaType(VIDEO, None, &format)?;
            let actual = reader.GetCurrentMediaType(VIDEO)?;
            let (width, height) = dimensions(&actual)?;
            let stride = actual
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .map(|s| s as i32)
                .or_else(|_| MFGetStrideForBitmapInfoHeader(MFVideoFormat_RGB32.data1, width))?;
            ensure!(
                stride.unsigned_abs() >= width * 4 && stride.unsigned_abs() <= 16384,
                "Invalid motion cover stride"
            );
            let (output_width, output_height) = output_dimensions(width, height, MAX_OUTPUT_EDGE);
            Ok(Self {
                reader,
                width,
                height,
                output_width,
                output_height,
                stride,
            })
        }
    }

    pub fn rewind(&self) -> Result<()> {
        let zero = windows::Win32::System::Com::StructuredStorage::PROPVARIANT::from(0i64);
        unsafe {
            self.reader
                .SetCurrentPosition(&windows::core::GUID::zeroed(), &zero)?;
        }
        Ok(())
    }

    pub fn next(&self) -> Result<Option<Frame>> {
        crate::render_probe::record(crate::render_probe::MOTION_DECODE);
        unsafe {
            for _ in 0..64 {
                let mut flags = 0;
                let mut sample = None;
                self.reader.ReadSample(
                    VIDEO,
                    0,
                    None,
                    Some(&mut flags),
                    None,
                    Some(&mut sample),
                )?;
                ensure!(
                    flags
                        & (MF_SOURCE_READERF_ERROR.0 | MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0)
                            as u32
                        == 0,
                    "Motion cover format changed or decoder failed"
                );
                if let Some(sample) = sample {
                    let duration = sample
                        .GetSampleDuration()
                        .unwrap_or(333333)
                        .clamp(83333, 10_000_000);
                    let buffer = sample.ConvertToContiguousBuffer()?;
                    let mut start = std::ptr::null_mut();
                    let mut len = 0;
                    buffer.Lock(&mut start, None, Some(&mut len))?;
                    // The locked bytes remain valid until Unlock. Check the row extent before constructing the slice.
                    let pitch = self.stride.unsigned_abs() as usize;
                    let row = self.width as usize * 4;
                    let h = self.height as usize;
                    let required = pitch * (h - 1) + row;
                    if start.is_null() || (len as usize) < required {
                        buffer.Unlock()?;
                        anyhow::bail!("Truncated motion cover frame");
                    }
                    let data = std::slice::from_raw_parts(start, required);
                    let pixels = copy_bgra_frame(
                        data,
                        self.width,
                        self.height,
                        self.stride,
                        self.output_width,
                        self.output_height,
                    );
                    buffer.Unlock()?;
                    // The atlas accepts BGRA; Media Foundation already produced that channel order.
                    let pixels =
                        image::RgbaImage::from_raw(self.output_width, self.output_height, pixels)
                            .ok_or_else(|| anyhow!("Invalid motion frame"))?;
                    return Ok(Some(Frame {
                        pixels: Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])),
                        duration: Duration::from_nanos(duration as u64 * 100),
                    }));
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    return Ok(None);
                }
            }
        }
        anyhow::bail!("Too many empty video samples")
    }
}

fn output_dimensions(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    if width <= max_edge && height <= max_edge {
        return (width, height);
    }
    let ratio = f64::from(max_edge) / f64::from(width.max(height));
    let out_w = (f64::from(width) * ratio).round().max(1.) as u32;
    let out_h = (f64::from(height) * ratio).round().max(1.) as u32;
    (out_w.min(max_edge), out_h.min(max_edge))
}

fn copy_bgra_frame(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    stride: i32,
    dst_w: u32,
    dst_h: u32,
) -> Vec<u8> {
    let pitch = stride.unsigned_abs() as usize;
    let sh = src_h as usize;
    let sw = src_w as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    let mut pixels = vec![0u8; dw * dh * 4];
    let row_slice = |y: usize| -> &[u8] {
        let row_y = if stride < 0 { sh - 1 - y } else { y };
        let offset = row_y * pitch;
        &src[offset..offset + sw * 4]
    };

    if dw == sw && dh == sh {
        for y in 0..dh {
            let src_row = row_slice(y);
            let dst_row = &mut pixels[y * dw * 4..(y + 1) * dw * 4];
            dst_row.copy_from_slice(src_row);
            for pixel in dst_row.as_chunks_mut::<4>().0 {
                pixel[3] = 255;
            }
        }
        return pixels;
    }

    let x_scale = src_w as f32 / dst_w as f32;
    let y_scale = src_h as f32 / dst_h as f32;
    let max_x = (sw - 1) as f32;
    let max_y = (sh - 1) as f32;
    let x_map: Vec<(usize, usize, u32)> = (0..dw)
        .map(|dx| {
            let sx = ((dx as f32 + 0.5) * x_scale - 0.5).clamp(0., max_x);
            let x0 = sx as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let wx = ((sx - x0 as f32) * 256. + 0.5) as u32;
            (x0 * 4, x1 * 4, wx)
        })
        .collect();

    for dy in 0..dh {
        let sy = ((dy as f32 + 0.5) * y_scale - 0.5).clamp(0., max_y);
        let y0 = sy as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let wy = ((sy - y0 as f32) * 256. + 0.5) as u32;
        let iy = 256 - wy;
        let row0 = row_slice(y0);
        let row1 = row_slice(y1);
        let dst_row = &mut pixels[dy * dw * 4..(dy + 1) * dw * 4];
        for (dx, &(x0, x1, wx)) in x_map.iter().enumerate() {
            let ix = 256 - wx;
            let out = &mut dst_row[dx * 4..dx * 4 + 4];
            for c in 0..3 {
                let top = u32::from(row0[x0 + c]) * ix + u32::from(row0[x1 + c]) * wx;
                let bot = u32::from(row1[x0 + c]) * ix + u32::from(row1[x1 + c]) * wx;
                out[c] = ((top * iy + bot * wy + 32_768) >> 16) as u8;
            }
            out[3] = 255;
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_dimensions_keep_small_frames_and_cap_oversized_motion_covers() {
        assert_eq!(output_dimensions(512, 512, MAX_OUTPUT_EDGE), (512, 512));
        assert_eq!(output_dimensions(1080, 1080, MAX_OUTPUT_EDGE), (768, 768));
        assert_eq!(output_dimensions(1920, 1080, MAX_OUTPUT_EDGE), (768, 432));
        assert_eq!(output_dimensions(2048, 2048, MAX_OUTPUT_EDGE), (768, 768));
    }

    #[test]
    fn copy_bgra_frame_flips_negative_stride_downscales_and_forces_opaque_alpha() {
        // 4x2 BGRA with bottom-up negative stride (row 0 in memory is bottom row).
        let mut src = vec![0u8; 4 * 2 * 4];
        for x in 0..4 {
            // Memory row 0 -> image bottom row (y=1): blue = 200, alpha = 0
            let bottom = x * 4;
            src[bottom..bottom + 4].copy_from_slice(&[200, 40, 20, 0]);
            // Memory row 1 -> image top row (y=0): blue = 20, alpha = 10
            let top = 16 + x * 4;
            src[top..top + 4].copy_from_slice(&[20, 100, 240, 10]);
        }

        let flipped = copy_bgra_frame(&src, 4, 2, -16, 4, 2);
        assert_eq!(&flipped[0..4], &[20, 100, 240, 255]);
        assert_eq!(&flipped[16..20], &[200, 40, 20, 255]);

        let downscaled = copy_bgra_frame(&src, 4, 2, -16, 2, 1);
        assert_eq!(downscaled.len(), 2 * 4);
        assert_eq!(downscaled[3], 255);
        assert_eq!(downscaled[7], 255);
        // Vertical average of top (20, 100, 240) and bottom (200, 40, 20) -> (110, 70, 130)
        assert!((i16::from(downscaled[0]) - 110).abs() <= 1);
        assert!((i16::from(downscaled[1]) - 70).abs() <= 1);
        assert!((i16::from(downscaled[2]) - 130).abs() <= 1);
    }
}
