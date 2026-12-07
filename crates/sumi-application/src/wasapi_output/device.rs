//! Device selection, accepted format and exclusive endpoint ownership.
use super::{conversion::OutputFormat, encoding::SampleEncoding};
use crate::player::OutputInfo;
use wasapi::{
    DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat, calculate_period_100ns,
};

pub(super) struct DeviceSession {
    device: wasapi::Device,
    endpoint: Option<ExclusiveEndpoint>,
    format: WaveFormat,
    period: i64,
    frames: usize,
}
impl DeviceSession {
    pub fn open(
        device_id: Option<usize>,
        sample_rate: usize,
        channels: usize,
    ) -> Result<(Self, OutputInfo, OutputFormat), String> {
        let device = select_render_device(device_id)?;
        let name = device
            .get_friendlyname()
            .unwrap_or_else(|_| "Unknown".to_string());
        log::info!("WASAPI: Opening device '{}' in exclusive mode", name);
        let client = device
            .get_iaudioclient()
            .map_err(|error| format!("Failed to get audio client: {error:?}"))?;
        let (client, format) = negotiate_exclusive_format(&device, client, sample_rate, channels)?;
        let output = accepted_output_info(name, &format)?;
        let encoding = match (
            format
                .get_subformat()
                .map_err(|error| format!("Unsupported WASAPI sample format: {error:?}"))?,
            format.get_bitspersample(),
        ) {
            (SampleType::Float, 32) => SampleEncoding::Float32,
            (SampleType::Int, 32) => SampleEncoding::Pcm32,
            (SampleType::Int, 24) => SampleEncoding::Pcm24,
            (SampleType::Int, 16) => SampleEncoding::Pcm16,
            _ => return Err("Unsupported WASAPI sample encoding".into()),
        };
        let output_format = OutputFormat {
            sample_rate: format.get_samplespersec(),
            channels: usize::from(format.get_nchannels()),
            bytes_per_frame: format.get_blockalign() as usize,
            encoding,
        };
        let (_, min_period) = client
            .get_device_period()
            .map_err(|error| format!("Failed to get device period: {error:?}"))?;
        // At least 10 ms or twice the device minimum avoids high-rate underruns.
        let safe_period = std::cmp::max(100_000, 2 * min_period);
        let period = client
            .calculate_aligned_period_near(safe_period, Some(128), &format)
            .map_err(|error| format!("Failed to calculate period: {error:?}"))?;
        log::info!(
            "WASAPI: Using {} Hz, {} ch, {}-bit, period {} (100ns units)",
            output.sample_rate,
            output.channels,
            output.bits_per_sample,
            period
        );
        let endpoint = ExclusiveEndpoint::open(&device, client, &format, period)?;
        let frames = endpoint.frames;
        Ok((
            Self {
                device,
                endpoint: Some(endpoint),
                format,
                period,
                frames,
            },
            output,
            output_format,
        ))
    }
    pub fn buffer_frames(&self) -> usize {
        self.frames
    }
    pub fn prime_and_start(&self, silence: &[u8]) -> Result<(), String> {
        self.endpoint()?.prime_and_start(silence)
    }
    pub fn start(&self) -> Result<(), String> {
        self.endpoint()?
            .client
            .start_stream()
            .map_err(|error| format!("WASAPI start: {error:?}"))
    }
    pub fn stop(&self) -> Result<(), String> {
        self.endpoint()?
            .client
            .stop_stream()
            .map_err(|error| format!("WASAPI stop: {error:?}"))
    }
    pub fn write(&self, frames: usize, bytes: &[u8]) -> Result<(), String> {
        self.endpoint()?
            .render
            .write_to_device(frames, bytes, None)
            .map_err(|error| format!("WASAPI device write: {error:?}"))
    }
    pub fn available_frames(&self) -> Result<usize, String> {
        self.endpoint()?
            .client
            .get_available_space_in_frames()
            .map(|frames| frames as usize)
            .map_err(|error| format!("WASAPI buffer space: {error:?}"))
    }
    pub fn wait_for_event(&self, timeout_ms: u32) -> Result<(), String> {
        self.endpoint()?
            .event
            .wait_for_event(timeout_ms)
            .map_err(|error| format!("WASAPI event wait: {error:?}"))
    }
    pub fn reopen(&mut self) -> Result<(), String> {
        drop(self.endpoint.take());
        let client = self
            .device
            .get_iaudioclient()
            .map_err(|error| format!("WASAPI seek client: {error}"))?;
        let replacement = ExclusiveEndpoint::open(&self.device, client, &self.format, self.period)?;
        if replacement.frames != self.frames {
            return Err("WASAPI seek changed device buffer size".into());
        }
        self.endpoint = Some(replacement);
        Ok(())
    }
    fn endpoint(&self) -> Result<&ExclusiveEndpoint, String> {
        self.endpoint
            .as_ref()
            .ok_or_else(|| "Missing WASAPI endpoint".into())
    }
}

pub(super) fn accepted_output_info(
    device_name: String,
    format: &WaveFormat,
) -> Result<OutputInfo, String> {
    let sample_type = format
        .get_subformat()
        .map_err(|e| format!("Unsupported WASAPI sample format: {e:?}"))?;
    let bits_per_sample = format.get_bitspersample();
    Ok(OutputInfo {
        device_name,
        sample_rate: format.get_samplespersec(),
        channels: format.get_nchannels(),
        sample_format: format!(
            "{bits_per_sample} 位{}",
            if sample_type == SampleType::Float {
                "浮点"
            } else {
                "整数"
            }
        ),
        bits_per_sample,
        exclusive_mode: true,
    })
}

const COMMON_WASAPI_SAMPLE_RATES: [usize; 6] = [192000, 176400, 96000, 88200, 48000, 44100];
const MAX_WASAPI_SAMPLE_RATE_CANDIDATES: usize = COMMON_WASAPI_SAMPLE_RATES.len() + 1;

fn build_candidate_sample_rates(
    requested_sample_rate: usize,
) -> ([usize; MAX_WASAPI_SAMPLE_RATE_CANDIDATES], usize) {
    let mut rates = [0usize; MAX_WASAPI_SAMPLE_RATE_CANDIDATES];
    let mut len = 0usize;

    rates[len] = requested_sample_rate;
    len += 1;

    for rate in COMMON_WASAPI_SAMPLE_RATES {
        if !rates[..len].contains(&rate) {
            rates[len] = rate;
            len += 1;
        }
    }

    (rates, len)
}

fn select_render_device(device_id: Option<usize>) -> Result<wasapi::Device, String> {
    let enumerator = DeviceEnumerator::new()
        .map_err(|error| format!("Failed to create device enumerator: {error:?}"))?;
    match device_id {
        Some(id) => {
            let collection = enumerator
                .get_device_collection(&Direction::Render)
                .map_err(|error| format!("Failed to get device collection: {error:?}"))?;
            let count = collection
                .get_nbr_devices()
                .map_err(|error| format!("Failed to get device count: {error:?}"))?;
            if id >= count as usize {
                return Err(format!(
                    "Device ID {id} not found (only {count} devices available)"
                ));
            }
            collection
                .get_device_at_index(id as u32)
                .map_err(|error| format!("Failed to get device at index {id}: {error:?}"))
        }
        None => enumerator
            .get_default_device(&Direction::Render)
            .map_err(|error| format!("Failed to get default device: {error:?}")),
    }
}

fn negotiate_exclusive_format(
    device: &wasapi::Device,
    mut audio_client: wasapi::AudioClient,
    sample_rate: usize,
    channels: usize,
) -> Result<(wasapi::AudioClient, WaveFormat), String> {
    let (candidate_sample_rates, candidate_sample_rate_count) =
        build_candidate_sample_rates(sample_rate);
    for &try_rate in &candidate_sample_rates[..candidate_sample_rate_count] {
        if try_rate != sample_rate {
            audio_client = device
                .get_iaudioclient()
                .map_err(|error| format!("Failed to get audio client: {error:?}"))?;
        }
        let formats_to_try = [
            WaveFormat::new(32, 32, &SampleType::Float, try_rate, channels, None),
            WaveFormat::new(24, 24, &SampleType::Int, try_rate, channels, None),
            WaveFormat::new(16, 16, &SampleType::Int, try_rate, channels, None),
        ];
        for format in &formats_to_try {
            match audio_client.is_supported_exclusive_with_quirks(format) {
                Ok(format) => {
                    log::info!("WASAPI: Format supported at {} Hz: {:?}", try_rate, format);
                    return Ok((audio_client, format));
                }
                Err(error) => {
                    log::debug!(
                        "WASAPI: Format not supported at {} Hz: {:?}",
                        try_rate,
                        error
                    );
                }
            }
        }
    }
    Err("No supported exclusive format found at any sample rate".into())
}

/// Own the endpoint interfaces in release order. Reopening after a seek is
/// control work on the output thread, never part of the DSP callback.
struct ExclusiveEndpoint {
    render: wasapi::AudioRenderClient,
    client: wasapi::AudioClient,
    event: wasapi::Handle,
    frames: usize,
}

impl ExclusiveEndpoint {
    fn open(
        device: &wasapi::Device,
        mut client: wasapi::AudioClient,
        format: &WaveFormat,
        period: i64,
    ) -> Result<Self, String> {
        let mode = StreamMode::EventsExclusive { period_hns: period };
        if let Err(error) = client.initialize_client(format, &Direction::Render, &mode) {
            if !format!("{error:?}").contains("BUFFER_SIZE_NOT_ALIGNED") {
                return Err(format!("Failed to initialize: {error:?}"));
            }
            let frames = client
                .get_buffer_size()
                .map_err(|e| format!("WASAPI aligned buffer size: {e}"))?;
            drop(client);
            client = device
                .get_iaudioclient()
                .map_err(|e| format!("WASAPI aligned client: {e}"))?;
            let mode = StreamMode::EventsExclusive {
                period_hns: calculate_period_100ns(
                    i64::from(frames),
                    i64::from(format.get_samplespersec()),
                ),
            };
            client
                .initialize_client(format, &Direction::Render, &mode)
                .map_err(|e| format!("Failed to initialize after alignment: {e}"))?;
        }
        let event = client
            .set_get_eventhandle()
            .map_err(|e| format!("WASAPI event handle: {e}"))?;
        let render = client
            .get_audiorenderclient()
            .map_err(|e| format!("WASAPI render client: {e}"))?;
        let frames = client
            .get_buffer_size()
            .map_err(|e| format!("WASAPI buffer size: {e}"))? as usize;
        Ok(Self {
            render,
            client,
            event,
            frames,
        })
    }

    fn prime_and_start(&self, silence: &[u8]) -> Result<(), String> {
        self.render
            .write_to_device(self.frames, silence, None)
            .map_err(|e| format!("WASAPI initial prime: {e}"))?;
        self.client
            .start_stream()
            .map_err(|e| format!("WASAPI start: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepted_output_info_uses_container_bits_and_actual_wave_format() {
        for (format, expected_bits, expected_label) in [
            (
                WaveFormat::new(32, 32, &SampleType::Float, 48_000, 2, None),
                32,
                "32 位浮点",
            ),
            (
                WaveFormat::new(24, 24, &SampleType::Int, 96_000, 6, None),
                24,
                "24 位整数",
            ),
            (
                WaveFormat::new(32, 24, &SampleType::Int, 96_000, 6, None),
                32,
                "32 位整数",
            ),
        ] {
            let info = accepted_output_info("Accepted endpoint".into(), &format).unwrap();
            assert_eq!(info.device_name, "Accepted endpoint");
            assert_eq!(info.bits_per_sample, expected_bits);
            assert_eq!(info.sample_format, expected_label);
            assert!(info.exclusive_mode);
            if expected_label == "32 位浮点" {
                assert_eq!((info.sample_rate, info.channels), (48_000, 2));
            } else {
                assert_eq!((info.sample_rate, info.channels), (96_000, 6));
            }
        }
    }

    #[test]
    fn candidate_sample_rates_keep_requested_first_and_deduplicate() {
        let (rates, len) = build_candidate_sample_rates(48000);

        assert_eq!(&rates[..len], &[48000, 192000, 176400, 96000, 88200, 44100]);
    }

    #[test]
    fn candidate_sample_rates_include_non_common_requested_rate() {
        let (rates, len) = build_candidate_sample_rates(384000);

        assert_eq!(
            &rates[..len],
            &[384000, 192000, 176400, 96000, 88200, 48000, 44100]
        );
    }
}
