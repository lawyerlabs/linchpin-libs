//! Bounded WebM/Opus decoding for assembled Capture streams.
//!
//! The caller supplies the assembled WebM byte stream (chunks
//! concatenated in order). This module reports only facts about the
//! supplied bytes; it does not know whether the final browser chunk
//! was sent, and a demux EOF is not proof of transport completion.
//! Chrome MediaRecorder streams normally end without a clean cluster
//! terminator: the demuxer reports `UnexpectedEof` after the last
//! packet (ffmpeg: "File ended prematurely"). That is accepted here
//! as an EOF fact, because rejecting it would reject known-good
//! Chrome output. A prefix missing its final chunk also demuxes and
//! decodes, just with fewer samples. The caller must therefore
//! confirm final upload count / acknowledgement before calling this
//! function; this crate never infers delivery from EOF. No network
//! access, no session lifecycle policy.
//!
//! Decoding is all-or-nothing: any demux or packet failure returns an
//! error and no segments. Output is canonical mono 16 kHz PCM16 WAV,
//! split into segments of at most `max_segment_samples`.

#![forbid(unsafe_code)]

use std::io::Cursor;

use hound::{SampleFormat, WavSpec, WavWriter};
use opus_rs::OpusDecoder;
use symphonia::core::codecs::audio::well_known::CODEC_ID_OPUS;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::{MediaSourceStream, ReadOnlySource};
use symphonia::default::formats::MkvReader;

use crate::whisper::resample_to_16k;

/// Hard bounds enforced before and during decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeLimits {
    /// Maximum accepted input byte length.
    pub max_input_bytes: usize,
    /// Maximum decoded frames per channel at the source sample rate.
    pub max_decoded_samples: usize,
    /// Maximum samples (at 16 kHz) per output WAV segment.
    pub max_segment_samples: usize,
}

impl Default for DecodeLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: 64 * 1024 * 1024,
            max_decoded_samples: 16_000 * 600,
            max_segment_samples: 16_000 * 30,
        }
    }
}

/// How the supplied bytes ended at the demuxer. This is a fact about
/// the bytes given to this function only; neither variant confirms
/// that the browser sent a final chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DemuxEof {
    /// The demuxer reached a clean end of stream.
    Clean,
    /// The demuxer reported unexpected EOF after at least one packet
    /// decoded. This is the normal Chrome MediaRecorder ending.
    UnexpectedEofAfterPackets,
}

/// Result of a successful decode: the segments plus the demux EOF fact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodeResult {
    pub segments: Vec<DecodedSegment>,
    pub demux_eof: DemuxEof,
}

/// One canonical mono 16 kHz PCM16 WAV segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedSegment {
    /// Complete WAV file bytes (44-byte header, PCM16, mono, 16 kHz).
    pub wav: Vec<u8>,
    /// Number of samples in `wav` (at 16 kHz).
    pub sample_count: usize,
    /// Sample offset of this segment within the decoded 16 kHz stream.
    pub start_sample: usize,
}

/// Typed decode failure. Carries no audio content and no upstream
/// error text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    EmptyInput,
    InputTooLarge,
    InvalidLimits,
    InvalidContainer,
    NoAudioTrack,
    UnsupportedCodec,
    InvalidOpusHead,
    UnsupportedTrack,
    DecodeFailed,
    DecodedLimitExceeded,
    NoAudio,
    WavWriteFailed,
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let msg = match self {
            Self::EmptyInput => "input is empty",
            Self::InputTooLarge => "input exceeds max_input_bytes",
            Self::InvalidLimits => "decode limits must be non-zero",
            Self::InvalidContainer => "input is not a demuxable WebM/Matroska stream",
            Self::NoAudioTrack => "no audio track found",
            Self::UnsupportedCodec => "audio track is not Opus",
            Self::InvalidOpusHead => "OpusHead header is missing or invalid",
            Self::UnsupportedTrack => "audio track parameters are unsupported",
            Self::DecodeFailed => "an Opus packet failed to decode",
            Self::DecodedLimitExceeded => "decoded audio exceeds max_decoded_samples",
            Self::NoAudio => "no audio samples decoded",
            Self::WavWriteFailed => "failed to write WAV segment",
        };
        write!(f, "webm decode failed: {msg}")
    }
}

impl std::error::Error for DecodeError {}

struct OpusHead {
    channels: usize,
    pre_skip: usize,
}

/// Parse the `OpusHead` carried in the track's codec-private data.
fn parse_opus_head(extra: &[u8]) -> Result<OpusHead, DecodeError> {
    // OpusHead: magic(8) version(1) channels(1) pre_skip(2 LE)
    // input_rate(4 LE) gain(2) mapping_family(1)
    if extra.len() < 19 || &extra[..8] != b"OpusHead" {
        return Err(DecodeError::InvalidOpusHead);
    }
    let channels = usize::from(extra[9]);
    if !(1..=2).contains(&channels) {
        return Err(DecodeError::InvalidOpusHead);
    }
    let pre_skip = u16::from_le_bytes([extra[10], extra[11]]) as usize;
    Ok(OpusHead { channels, pre_skip })
}

/// Seekable shared cursor so hound can rewrite the header after writing.
struct SharedCursor(std::rc::Rc<std::cell::RefCell<Cursor<Vec<u8>>>>);

impl std::io::Write for SharedCursor {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.borrow_mut().flush()
    }
}

impl std::io::Seek for SharedCursor {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.0.borrow_mut().seek(pos)
    }
}

fn write_wav(samples: &[i16]) -> Result<Vec<u8>, DecodeError> {
    let spec = WavSpec {
        channels: 1,
        sample_rate: 16_000,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let shared = std::rc::Rc::new(std::cell::RefCell::new(Cursor::new(Vec::new())));
    let mut writer = WavWriter::new(SharedCursor(shared.clone()), spec)
        .map_err(|_| DecodeError::WavWriteFailed)?;
    for sample in samples {
        writer
            .write_sample(*sample)
            .map_err(|_| DecodeError::WavWriteFailed)?;
    }
    writer.flush().map_err(|_| DecodeError::WavWriteFailed)?;
    drop(writer);
    Ok(shared.borrow().get_ref().clone())
}

/// Validate a decoder-reported frame count before slicing the output
/// buffer: the interleaved sample count must fit the buffer exactly.
fn checked_interleaved_len(frames: usize, channels: usize, buffer_len: usize) -> Option<usize> {
    frames
        .checked_mul(channels)
        .filter(|len| *len <= buffer_len)
}

/// Decode an assembled WebM/Opus stream into mono 16 kHz PCM16 WAV segments.
/// The returned [`DemuxEof`] describes only the supplied bytes; the
/// caller must confirm transport completion separately.
pub fn decode_webm_opus(input: &[u8], limits: &DecodeLimits) -> Result<DecodeResult, DecodeError> {
    if limits.max_input_bytes == 0
        || limits.max_decoded_samples == 0
        || limits.max_segment_samples == 0
    {
        return Err(DecodeError::InvalidLimits);
    }
    if input.is_empty() {
        return Err(DecodeError::EmptyInput);
    }
    if input.len() > limits.max_input_bytes {
        return Err(DecodeError::InputTooLarge);
    }

    let source = ReadOnlySource::new(Cursor::new(input.to_vec()));
    let mss = MediaSourceStream::new(Box::new(source), Default::default());
    let mut format = MkvReader::try_new(mss, FormatOptions::default())
        .map_err(|_| DecodeError::InvalidContainer)?;

    let (track_id, sample_rate, channels, pre_skip) = {
        let track = format
            .default_track(TrackType::Audio)
            .ok_or(DecodeError::NoAudioTrack)?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or(DecodeError::UnsupportedTrack)?;
        if params.codec != CODEC_ID_OPUS {
            return Err(DecodeError::UnsupportedCodec);
        }
        let sample_rate = params.sample_rate.ok_or(DecodeError::UnsupportedTrack)?;
        if sample_rate != 48_000 {
            return Err(DecodeError::UnsupportedTrack);
        }
        let head = parse_opus_head(
            params
                .extra_data
                .as_deref()
                .ok_or(DecodeError::InvalidOpusHead)?,
        )?;
        (track.id, sample_rate, head.channels, head.pre_skip)
    };
    let mut decoder = OpusDecoder::new(sample_rate as i32, channels)
        .map_err(|_| DecodeError::UnsupportedTrack)?;
    let mut mono = Vec::new();
    let mut decoded_frames: usize = 0;
    let mut remaining_pre_skip = pre_skip;
    let mut demux_eof = DemuxEof::Clean;
    // Opus packets carry at most 120 ms of 48 kHz audio per channel.
    let max_frames = 5_760;
    let mut buffer = vec![0.0f32; max_frames * channels];
    loop {
        let (packet, padding_ns) = match format.next_packet_with_discard_padding() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            // Chrome MediaRecorder streams normally end without a clean
            // cluster terminator: the demuxer reports UnexpectedEof
            // after the last packet (ffmpeg: "File ended prematurely").
            // Record it as an EOF fact once packets have decoded; any
            // other error, or EOF before the first packet, is fatal.
            // This says nothing about whether the final chunk arrived.
            Err(symphonia::core::errors::Error::IoError(ref e))
                if decoded_frames > 0 && e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                demux_eof = DemuxEof::UnexpectedEofAfterPackets;
                break;
            }
            Err(_) => return Err(DecodeError::DecodeFailed),
        };
        if packet.track_id != track_id || packet.data.is_empty() {
            continue;
        }
        let frames = decoder
            .decode(&packet.data, max_frames, &mut buffer)
            .map_err(|_| DecodeError::DecodeFailed)?;
        decoded_frames = decoded_frames
            .checked_add(frames)
            .ok_or(DecodeError::DecodedLimitExceeded)?;
        if decoded_frames > limits.max_decoded_samples {
            return Err(DecodeError::DecodedLimitExceeded);
        }
        let padding = (u128::from(padding_ns.unsigned_abs()) * u128::from(sample_rate)
            + 500_000_000)
            / 1_000_000_000;
        let padding = usize::try_from(padding).map_err(|_| DecodeError::DecodeFailed)?;
        let (start_padding, end_padding) = if padding_ns < 0 {
            (padding, 0)
        } else {
            (0, padding)
        };
        let valid_end = frames
            .checked_sub(end_padding)
            .filter(|end| *end >= start_padding)
            .ok_or(DecodeError::DecodeFailed)?;
        let skip = remaining_pre_skip.min(valid_end - start_padding);
        remaining_pre_skip -= skip;
        let start = checked_interleaved_len(start_padding + skip, channels, buffer.len())
            .ok_or(DecodeError::DecodeFailed)?;
        let end = checked_interleaved_len(valid_end, channels, buffer.len())
            .ok_or(DecodeError::DecodeFailed)?;
        for frame in buffer[start..end].chunks_exact(channels) {
            let mean = frame.iter().sum::<f32>() / channels as f32;
            mono.push((mean.clamp(-1.0, 1.0) * 32_767.0).round() as i16);
        }
    }
    if mono.is_empty() {
        return Err(DecodeError::NoAudio);
    }

    let resampled = resample_to_16k(sample_rate, &mono);
    let samples16: Vec<i16> = resampled
        .iter()
        .map(|v| (v.clamp(-1.0, 1.0) * 32_767.0).round() as i16)
        .collect();
    if samples16.is_empty() {
        return Err(DecodeError::NoAudio);
    }

    let mut segments = Vec::new();
    let mut start_sample = 0usize;
    for chunk in samples16.chunks(limits.max_segment_samples) {
        segments.push(DecodedSegment {
            wav: write_wav(chunk)?,
            sample_count: chunk.len(),
            start_sample,
        });
        start_sample = start_sample
            .checked_add(chunk.len())
            .ok_or(DecodeError::DecodeFailed)?;
    }
    Ok(DecodeResult {
        segments,
        demux_eof,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_and_oversized_input() {
        let limits = DecodeLimits {
            max_input_bytes: 4,
            max_decoded_samples: 16,
            max_segment_samples: 16,
        };
        assert_eq!(decode_webm_opus(&[], &limits), Err(DecodeError::EmptyInput));
        assert_eq!(
            decode_webm_opus(b"12345", &limits),
            Err(DecodeError::InputTooLarge)
        );
    }

    #[test]
    fn rejects_zero_limits() {
        let limits = DecodeLimits {
            max_input_bytes: 0,
            max_decoded_samples: 1,
            max_segment_samples: 1,
        };
        assert_eq!(
            decode_webm_opus(b"x", &limits),
            Err(DecodeError::InvalidLimits)
        );
    }

    #[test]
    fn rejects_malformed_payload() {
        assert_eq!(
            decode_webm_opus(b"not a webm stream", &DecodeLimits::default()),
            Err(DecodeError::InvalidContainer)
        );
    }

    #[test]
    fn checked_interleaved_len_rejects_overflow_and_overrun() {
        assert_eq!(checked_interleaved_len(960, 2, 1920), Some(1920));
        assert_eq!(checked_interleaved_len(961, 2, 1920), None);
        assert_eq!(checked_interleaved_len(usize::MAX, 2, 1920), None);
        assert_eq!(checked_interleaved_len(0, 2, 0), Some(0));
    }

    #[test]
    fn parses_opus_head() {
        let mut head = b"OpusHead".to_vec();
        head.push(1);
        head.push(2);
        head.extend_from_slice(&312u16.to_le_bytes());
        head.extend_from_slice(&48_000u32.to_le_bytes());
        head.extend_from_slice(&0i16.to_le_bytes());
        head.push(0);
        let parsed = parse_opus_head(&head).unwrap();
        assert_eq!(parsed.channels, 2);
        assert_eq!(parsed.pre_skip, 312);
        assert!(parse_opus_head(b"OpusHead").is_err());
    }
}
