//! Device-independent packing of interleaved floating-point PCM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SampleEncoding {
    Float32,
    Pcm32,
    Pcm24,
    Pcm16,
}

impl SampleEncoding {
    pub fn is_integer(self) -> bool {
        self != Self::Float32
    }
    pub fn bits(self) -> u16 {
        match self {
            Self::Float32 | Self::Pcm32 => 32,
            Self::Pcm24 => 24,
            Self::Pcm16 => 16,
        }
    }
    pub fn encode(self, src: &[f32], dst: &mut [u8]) {
        if self == Self::Float32 {
            copy_f32_slice_to_le_bytes(src, dst);
        } else if self == Self::Pcm32 {
            for (i, sample) in src.iter().enumerate() {
                let sample_i32 = (*sample as f64 * 2147483648.0)
                    .round()
                    .clamp(-2147483648.0, 2147483647.0) as i32;
                let bytes = sample_i32.to_le_bytes();
                let offset = i * 4;
                if offset + 4 <= dst.len() {
                    dst[offset..offset + 4].copy_from_slice(&bytes);
                }
            }
        } else if self == Self::Pcm24 {
            for (i, sample) in src.iter().enumerate() {
                let sample_i32 = (*sample as f64 * 8388608.0)
                    .round()
                    .clamp(-8388608.0, 8388607.0) as i32;
                let bytes = sample_i32.to_le_bytes();
                let offset = i * 3;
                if offset + 3 <= dst.len() {
                    dst[offset..offset + 3].copy_from_slice(&bytes[0..3]);
                }
            }
        } else if self == Self::Pcm16 {
            for (i, sample) in src.iter().enumerate() {
                let sample_i16 = (*sample as f64 * 32768.0).round().clamp(-32768.0, 32767.0) as i16;
                let bytes = sample_i16.to_le_bytes();
                let offset = i * 2;
                if offset + 2 <= dst.len() {
                    dst[offset..offset + 2].copy_from_slice(&bytes);
                }
            }
        }
    }
}

#[inline]
fn copy_f32_slice_to_le_bytes(src: &[f32], dst: &mut [u8]) {
    let byte_len = std::mem::size_of_val(src);
    debug_assert!(dst.len() >= byte_len);

    if cfg!(target_endian = "little") {
        // SAFETY: f32 is a plain 4-byte scalar, src is valid for byte_len
        // bytes, and Windows/WASAPI targets are little-endian. The resulting
        // byte slice is read-only and copied before src is mutated again.
        let src_bytes = unsafe { std::slice::from_raw_parts(src.as_ptr().cast::<u8>(), byte_len) };
        dst[..byte_len].copy_from_slice(src_bytes);
    } else {
        for (sample, out) in src
            .iter()
            .zip(dst[..byte_len].as_chunks_mut::<4>().0.iter_mut())
        {
            out.copy_from_slice(&sample.to_le_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn write_output_samples_uses_bulk_32_float_bytes() {
        let samples = [0.0f32, 0.5, -1.0, 1.0];
        let mut bytes = vec![0u8; samples.len() * 4];

        SampleEncoding::Float32.encode(&samples, &mut bytes);

        let expected = samples
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect::<Vec<_>>();
        assert_eq!(bytes, expected);
    }

    #[test]
    fn write_output_samples_supports_32_bit_integer() {
        let samples = [0.0f32, 1.0, -1.0, 0.5];
        let mut bytes = vec![0u8; samples.len() * 4];

        SampleEncoding::Pcm32.encode(&samples, &mut bytes);

        let expected_values = [0i32, 2147483647, -2147483648, 1073741824];
        let expected = expected_values
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect::<Vec<_>>();
        assert_eq!(bytes, expected);
    }

    #[test]
    fn write_output_samples_preserves_24_bit_integer_layout() {
        let samples = [0.0f32, 1.0, -1.0, 0.5];
        let mut bytes = vec![0u8; samples.len() * 3];

        SampleEncoding::Pcm24.encode(&samples, &mut bytes);

        let expected_values = [0i32, 8388607, -8388608, 4194304];
        let expected = expected_values
            .iter()
            .flat_map(|sample| sample.to_le_bytes()[0..3].to_vec())
            .collect::<Vec<_>>();
        assert_eq!(bytes, expected);
    }

    #[test]
    fn write_output_samples_preserves_16_bit_integer_layout() {
        let samples = [0.0f32, 1.0, -1.0, 0.5];
        let mut bytes = vec![0u8; samples.len() * 2];

        SampleEncoding::Pcm16.encode(&samples, &mut bytes);

        let expected_values = [0i16, 32767, -32768, 16384];
        let expected = expected_values
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect::<Vec<_>>();
        assert_eq!(bytes, expected);
    }
}
