//! A silent Media Foundation source reader confined to one COM apartment.
use anyhow::{Result, anyhow, ensure};
use gpui_kit::RenderImage;
use std::{sync::Arc, time::Duration};
use windows::Win32::{Media::MediaFoundation::*, System::Com::*, UI::Shell::SHCreateMemStream};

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
            Ok(Self {
                reader,
                width,
                height,
                stride,
            })
        }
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
                    let mut pixels = Vec::with_capacity(row * h);
                    for y in 0..h {
                        let offset = if self.stride < 0 { h - y - 1 } else { y } * pitch;
                        pixels.extend_from_slice(&data[offset..offset + row]);
                    }
                    buffer.Unlock()?;
                    for pixel in pixels.as_chunks_mut::<4>().0 {
                        pixel[3] = 255;
                    }
                    // The atlas accepts BGRA; Media Foundation already produced that channel order.
                    let pixels = image::RgbaImage::from_raw(self.width, self.height, pixels)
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
