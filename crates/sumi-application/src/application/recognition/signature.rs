//! Rust port of the MIT-licensed Shazam signature generator by Hiten Patel.
//! See `crates/sumi-application/SIGNATURE-LICENSE-MIT.txt`.

use std::sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
};

const SAMPLE_RATE: usize = 16_000;
const FFT_SIZE: usize = 2_048;
const HOP_SIZE: usize = 128;
const BIN_COUNT: usize = FFT_SIZE / 2 + 1;
const RING_SIZE: usize = 256;
const MAX_TIME_SAMPLES: usize = SAMPLE_RATE * 31 / 10;
const MAX_CAPTURE_SAMPLES: usize = SAMPLE_RATE * 8;
const MAX_PEAKS: usize = 255;

#[derive(Clone, Copy)]
struct Peak {
    frame: usize,
    magnitude: u16,
    frequency_bin: u16,
}

struct SignatureGenerator {
    samples: [f64; FFT_SIZE],
    sample_pos: usize,
    fft: Vec<f64>,
    spread: Vec<f64>,
    real: [f64; FFT_SIZE],
    imag: [f64; FFT_SIZE],
    magnitudes: [f64; BIN_COUNT],
    spread_work: [f64; BIN_COUNT],
    fft_pos: usize,
    spread_pos: usize,
    spread_count: usize,
    sample_count: usize,
    peaks: [Vec<Peak>; 4],
}

impl SignatureGenerator {
    fn new() -> Self {
        Self {
            samples: [0.0; FFT_SIZE],
            sample_pos: 0,
            fft: vec![0.0; RING_SIZE * BIN_COUNT],
            spread: vec![0.0; RING_SIZE * BIN_COUNT],
            real: [0.0; FFT_SIZE],
            imag: [0.0; FFT_SIZE],
            magnitudes: [0.0; BIN_COUNT],
            spread_work: [0.0; BIN_COUNT],
            fft_pos: 0,
            spread_pos: 0,
            spread_count: 0,
            sample_count: 0,
            peaks: std::array::from_fn(|_| Vec::with_capacity(MAX_PEAKS / 4)),
        }
    }

    fn generate(mut self, pcm: &[i16], canceled: Option<&AtomicBool>) -> Option<Vec<u8>> {
        let pcm = pcm.get(..pcm.len().min(MAX_CAPTURE_SAMPLES))?;
        for hop in pcm.as_chunks::<HOP_SIZE>().0 {
            if canceled.is_some_and(|canceled| canceled.load(Ordering::Relaxed)) {
                return None;
            }
            if self.sample_count >= MAX_TIME_SAMPLES
                && self.peaks.iter().map(Vec::len).sum::<usize>() >= MAX_PEAKS
            {
                break;
            }
            for &sample in hop {
                self.samples[self.sample_pos] = f64::from(sample);
                self.sample_pos = (self.sample_pos + 1) % FFT_SIZE;
            }
            self.sample_count += HOP_SIZE;
            self.fft_frame();
            self.spread_frame();
            if self.spread_count >= 46 {
                self.recognize_peaks();
            }
        }
        if self.peaks.iter().all(Vec::is_empty) {
            return None;
        }
        Some(self.encode())
    }

    fn fft_frame(&mut self) {
        let window = hanning_window();
        for (index, (sample, &weight)) in (0..FFT_SIZE)
            .map(|index| self.samples[(self.sample_pos + index) % FFT_SIZE])
            .zip(window.iter())
            .enumerate()
        {
            self.real[index] = sample * weight;
            self.imag[index] = 0.0;
        }
        fft(&mut self.real, &mut self.imag);
        for index in 0..BIN_COUNT {
            let real = self.real[index];
            let imaginary = self.imag[index];
            self.magnitudes[index] =
                ((real * real + imaginary * imaginary) / 131_072.0).max(1.0e-10);
        }
        let start = self.fft_pos * BIN_COUNT;
        self.fft[start..start + BIN_COUNT].copy_from_slice(&self.magnitudes);
        self.fft_pos = (self.fft_pos + 1) % RING_SIZE;
    }

    fn spread_frame(&mut self) {
        let origin = (self.fft_pos + RING_SIZE - 1) % RING_SIZE * BIN_COUNT;
        self.spread_work
            .copy_from_slice(&self.fft[origin..origin + BIN_COUNT]);
        for index in 0..BIN_COUNT - 2 {
            self.spread_work[index] = self.spread_work[index]
                .max(self.spread_work[index + 1])
                .max(self.spread_work[index + 2]);
        }

        for bin in 0..BIN_COUNT {
            let mut maximum = self.spread_work[bin];
            for offset in [-1_isize, -3, -6] {
                let ring = ring_offset(self.spread_pos, offset);
                let index = ring * BIN_COUNT + bin;
                self.spread[index] = self.spread[index].max(maximum);
                maximum = maximum.max(self.spread[index]);
            }
        }

        let start = self.spread_pos * BIN_COUNT;
        self.spread[start..start + BIN_COUNT].copy_from_slice(&self.spread_work);
        self.spread_pos = (self.spread_pos + 1) % RING_SIZE;
        self.spread_count += 1;
    }

    fn recognize_peaks(&mut self) {
        let fft_start = (self.fft_pos + RING_SIZE - 46) % RING_SIZE * BIN_COUNT;
        let fft_minus_46 = &self.fft[fft_start..fft_start + BIN_COUNT];
        let spread_minus_49 = (self.spread_pos + RING_SIZE - 49) % RING_SIZE * BIN_COUNT;
        let spread_minus_53 = (self.spread_pos + RING_SIZE - 53) % RING_SIZE * BIN_COUNT;
        let spread_minus_45 = (self.spread_pos + RING_SIZE - 45) % RING_SIZE * BIN_COUNT;

        for bin in 10..1015.min(BIN_COUNT - 1) {
            if fft_minus_46[bin] < 1.0 / 64.0
                || fft_minus_46[bin] < self.spread[spread_minus_49 + bin - 1]
            {
                continue;
            }

            let mut maximum_neighbor = 0.0_f64;
            for offset in [-10_isize, -7, -4, -3, 1, 2, 5, 8] {
                let neighbor = bin as isize + offset;
                if (0..BIN_COUNT as isize).contains(&neighbor) {
                    maximum_neighbor =
                        maximum_neighbor.max(self.spread[spread_minus_49 + neighbor as usize]);
                }
            }
            if fft_minus_46[bin] <= maximum_neighbor {
                continue;
            }

            let mut maximum_time_neighbor = maximum_neighbor;
            for row in [spread_minus_53, spread_minus_45] {
                maximum_time_neighbor = maximum_time_neighbor.max(self.spread[row + bin - 1]);
            }
            for offset in (165..=200).step_by(7).chain((214..=250).step_by(7)) {
                let row = ring_offset(self.spread_pos, offset);
                maximum_time_neighbor =
                    maximum_time_neighbor.max(self.spread[row * BIN_COUNT + bin - 1]);
            }
            if fft_minus_46[bin] <= maximum_time_neighbor {
                continue;
            }

            let before = fft_minus_46[bin - 1];
            let center = fft_minus_46[bin];
            let after = fft_minus_46[bin + 1];
            let magnitude = |value: f64| value.max(1.0 / 64.0).ln() * 1477.3 + 6144.0;
            let peak_magnitude = magnitude(center);
            let variation = peak_magnitude * 2.0 - magnitude(before) - magnitude(after);
            let correction = if variation == 0.0 {
                0.0
            } else {
                (magnitude(after) - magnitude(before)) * 32.0 / variation
            };
            let corrected_bin = (bin as f64 * 64.0 + correction) as i32;
            let frequency = corrected_bin as f64 * (SAMPLE_RATE as f64 / 2.0 / 1024.0 / 64.0);
            let band = match frequency {
                hz if hz < 250.0 => continue,
                hz if hz < 520.0 => 0,
                hz if hz < 1450.0 => 1,
                hz if hz < 3500.0 => 2,
                hz if hz <= 5500.0 => 3,
                _ => continue,
            };
            self.peaks[band].push(Peak {
                frame: self.spread_count - 46,
                magnitude: peak_magnitude as u16,
                frequency_bin: corrected_bin as u16,
            });
        }
    }

    fn encode(self) -> Vec<u8> {
        let mut content = Vec::new();
        for (band, band_peaks) in self.peaks.iter().enumerate() {
            if band_peaks.is_empty() {
                continue;
            }
            let mut peaks = Vec::new();
            let mut previous = 0;
            for peak in band_peaks {
                let delta = peak.frame - previous;
                if delta >= 255 {
                    push_u8(&mut peaks, 0xff);
                    push_u32(&mut peaks, peak.frame as u32);
                    previous = peak.frame;
                }
                push_u8(&mut peaks, (peak.frame - previous) as u8);
                push_u16(&mut peaks, peak.magnitude);
                push_u16(&mut peaks, peak.frequency_bin);
                previous = peak.frame;
            }
            push_u32(&mut content, 0x6003_0040 + band as u32);
            push_u32(&mut content, peaks.len() as u32);
            content.extend_from_slice(&peaks);
            content.resize(content.len() + (4 - peaks.len() % 4) % 4, 0);
        }

        let mut signature = vec![0; 56 + content.len()];
        put_u32(&mut signature, 0, 0xcafe_2580);
        put_u32(&mut signature, 8, (content.len() + 8) as u32);
        put_u32(&mut signature, 12, 0x9411_9c00);
        put_u32(&mut signature, 28, 3 << 27);
        put_u32(
            &mut signature,
            40,
            (self.sample_count + (SAMPLE_RATE * 24 / 100)) as u32,
        );
        put_u32(&mut signature, 44, (15 << 19) + 0x40000);
        put_u32(&mut signature, 48, 0x4000_0000);
        put_u32(&mut signature, 52, (content.len() + 8) as u32);
        signature[56..].copy_from_slice(&content);
        let mut crc = crc32fast::Hasher::new();
        crc.update(&signature[8..]);
        put_u32(&mut signature, 4, crc.finalize());
        signature
    }
}

#[cfg(test)]
pub(crate) fn generate(pcm: &[i16]) -> Option<Vec<u8>> {
    SignatureGenerator::new().generate(pcm, None)
}

pub(crate) fn generate_cancellable(pcm: &[i16], canceled: &AtomicBool) -> Option<Vec<u8>> {
    SignatureGenerator::new().generate(pcm, Some(canceled))
}

fn hanning_window() -> &'static [f64; FFT_SIZE] {
    static WINDOW: OnceLock<[f64; FFT_SIZE]> = OnceLock::new();
    WINDOW.get_or_init(|| {
        std::array::from_fn(|index| {
            let phase = 2.0 * std::f64::consts::PI * index as f64 / (FFT_SIZE - 1) as f64;
            0.5 * (1.0 - phase.cos())
        })
    })
}

fn fft(real: &mut [f64; FFT_SIZE], imag: &mut [f64; FFT_SIZE]) {
    let mut reversed = 0;
    for index in 0..FFT_SIZE {
        if reversed > index {
            real.swap(index, reversed);
            imag.swap(index, reversed);
        }
        let mut bit = FFT_SIZE / 2;
        while bit >= 1 && reversed >= bit {
            reversed -= bit;
            bit /= 2;
        }
        reversed += bit;
    }

    let mut step = 1;
    while step < FFT_SIZE {
        let half_step = step;
        step *= 2;
        let angle = -std::f64::consts::PI / half_step as f64;
        let (w_real, w_imag) = (angle.cos(), angle.sin());
        let (mut current_real, mut current_imag) = (1.0, 0.0);
        for offset in 0..half_step {
            let mut index = offset;
            while index < FFT_SIZE {
                let paired = index + half_step;
                let temp_real = current_real * real[paired] - current_imag * imag[paired];
                let temp_imag = current_real * imag[paired] + current_imag * real[paired];
                real[paired] = real[index] - temp_real;
                imag[paired] = imag[index] - temp_imag;
                real[index] += temp_real;
                imag[index] += temp_imag;
                index += step;
            }
            (current_real, current_imag) = (
                current_real * w_real - current_imag * w_imag,
                current_real * w_imag + current_imag * w_real,
            );
        }
    }
}

fn ring_offset(position: usize, offset: isize) -> usize {
    (position as isize + offset).rem_euclid(RING_SIZE as isize) as usize
}

fn push_u8(output: &mut Vec<u8>, value: u8) {
    output.push(value);
}

fn push_u16(output: &mut Vec<u8>, value: u16) {
    output.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(output: &mut Vec<u8>, value: u32) {
    output.extend_from_slice(&value.to_le_bytes());
}

fn put_u32(output: &mut [u8], offset: usize, value: u32) {
    output[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::{generate, generate_cancellable};
    use sha2::{Digest, Sha256};
    use std::{
        f64::consts::PI,
        sync::atomic::{AtomicBool, Ordering},
    };

    fn test_samples() -> Vec<i16> {
        let sample_rate = 16_000.0;
        (0..sample_rate as usize * 4)
            .map(|index| {
                let time = index as f64 / sample_rate;
                let amplitude = 0.6 + 0.4 * (2.0 * PI * 1.5 * time).sin();
                (amplitude
                    * (8_000.0 * (2.0 * PI * 440.0 * time).sin()
                        + 4_000.0 * (2.0 * PI * 1_000.0 * time).sin()
                        + 2_000.0 * (2.0 * PI * 3_000.0 * time).sin())) as i16
            })
            .collect()
    }

    #[test]
    fn golden_fixture_pcm_matches_the_reference_samples() {
        let bytes = test_samples()
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .collect::<Vec<_>>();
        let digest = Sha256::digest(bytes);
        assert_eq!(
            format!("{digest:x}"),
            "9fe2f813b908fe2061c3d85a7e79a75deee6ea2dfc29dd6b06284db0b1ed5ea0"
        );
    }

    #[test]
    fn signature_has_a_valid_header_checksum_and_stable_result() {
        let samples = test_samples();
        let signature = generate(&samples).expect("signature should contain peaks");
        let repeated = generate(&samples).expect("same samples should remain identifiable");
        assert_eq!(signature, repeated);
        assert_eq!(
            format!("{:x}", Sha256::digest(&signature)),
            "3ddf80a70d2e19cc557f007c17534d5fb3fd2997af77ddf9282dfbe43e8f4a67"
        );
        assert_eq!(
            u32::from_le_bytes(signature[0..4].try_into().unwrap()),
            0xcafe_2580
        );
        assert_eq!(
            u32::from_le_bytes(signature[12..16].try_into().unwrap()),
            0x9411_9c00
        );
        assert_eq!(
            u32::from_le_bytes(signature[8..12].try_into().unwrap()) as usize,
            signature.len() - 48
        );
        assert_eq!(
            u32::from_le_bytes(signature[48..52].try_into().unwrap()),
            0x4000_0000
        );
        let mut crc = crc32fast::Hasher::new();
        crc.update(&signature[8..]);
        assert_eq!(
            u32::from_le_bytes(signature[4..8].try_into().unwrap()),
            crc.finalize()
        );
        let band = u32::from_le_bytes(signature[56..60].try_into().unwrap());
        assert!((0x6003_0040..=0x6003_0043).contains(&band));
    }

    #[test]
    fn silence_has_no_signature_and_input_is_capped_to_one_window() {
        assert!(generate(&vec![0; 16_000 * 4]).is_none());
        let signature = generate(&test_samples()).expect("tone fixture should match");
        assert!(signature.len() < 16_000);
    }

    #[test]
    fn canceled_generation_stops_before_allocating_signature_output() {
        let canceled = AtomicBool::new(true);
        assert!(generate_cancellable(&test_samples(), &canceled).is_none());
        assert!(canceled.load(Ordering::Relaxed));
    }
}
