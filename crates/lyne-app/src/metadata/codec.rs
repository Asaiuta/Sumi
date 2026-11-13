//! Container probing for the library's encoding label. Scan workers do this
//! once alongside tag extraction; statistics never open media files.
use std::{fs::File, path::Path};
use symphonia::core::{
    formats::{probe::Hint, TrackType},
    io::MediaSourceStream,
};

pub fn read_local_codec(path: &str) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut hint = Hint::new();
    if let Some(extension) = Path::new(path).extension().and_then(|s| s.to_str()) {
        hint.with_extension(extension);
    }
    probe_codec(
        MediaSourceStream::new(Box::new(file), Default::default()),
        &hint,
    )
}

fn probe_codec(stream: MediaSourceStream, hint: &Hint) -> Option<String> {
    let format = symphonia::default::get_probe()
        .probe(hint, stream, Default::default(), Default::default())
        .ok()?;
    let params = format
        .default_track(TrackType::Audio)?
        .codec_params
        .as_ref()?
        .audio()?;
    let decoder = symphonia::default::get_codecs().get_audio_decoder(params.codec)?;
    Some(decoder.codec.info.short_name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn wave(format: u16, bits: u16) -> Vec<u8> {
        let width = bits / 8;
        let samples = 64_u32 * u32::from(width);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + samples).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16_u32.to_le_bytes());
        bytes.extend_from_slice(&format.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&48000_u32.to_le_bytes());
        bytes.extend_from_slice(&(48000_u32 * u32::from(width)).to_le_bytes());
        bytes.extend_from_slice(&width.to_le_bytes());
        bytes.extend_from_slice(&bits.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&samples.to_le_bytes());
        bytes.resize(44 + samples as usize, 0);
        bytes
    }

    #[test]
    fn encoding_comes_from_audio_headers_even_with_the_wrong_extension() {
        let mut hint = Hint::new();
        hint.with_extension("mp3");
        for (format, bits, expected) in [(1, 16, "pcm_s16le"), (3, 32, "pcm_f32le")] {
            let stream = MediaSourceStream::new(
                Box::new(Cursor::new(wave(format, bits))),
                Default::default(),
            );
            assert_eq!(probe_codec(stream, &hint).as_deref(), Some(expected));
        }
        let stream = MediaSourceStream::new(Box::new(Cursor::new(vec![0; 64])), Default::default());
        assert_eq!(probe_codec(stream, &hint), None);
    }
}
