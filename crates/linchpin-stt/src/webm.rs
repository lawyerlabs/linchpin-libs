//! Bounded WebM/Opus decoding for assembled Capture streams.
//!
//! The caller supplies the assembled WebM byte stream (chunks
//! concatenated in order). This module reports only facts about the
//! supplied bytes; it does not know whether the final browser chunk
//! was sent, and a demux EOF is not proof of transport completion.
//! Chrome can end an open-sized cluster at a packet boundary. A stream
//! prefix ending at the same kind of boundary can decode successfully too.
//! The caller must confirm the final upload independently of demuxing.
//!
//! Decoding is all-or-nothing: any demux or packet failure returns an
//! error and no segments. Output is canonical mono 16 kHz PCM16 WAV,
//! split into segments of at most `max_segment_samples`.

#![forbid(unsafe_code)]

use std::io::Cursor;

use hound::{SampleFormat, WavSpec, WavWriter};
use opus_rs::OpusDecoder;
use webm_iterable::{
    WebmIterator,
    matroska_spec::{Block, Master, MatroskaSpec},
};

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

/// Canonical WAV segments decoded from the supplied bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodeResult {
    pub segments: Vec<DecodedSegment>,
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
    if extra.len() != 19
        || &extra[..8] != b"OpusHead"
        || extra[8] != 1
        || extra[18] != 0
        || extra[16..18] != [0, 0]
    {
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
/// The caller must verify transport completion separately.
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

    use MatroskaSpec::{
        BlockGroup, CodecID, CodecPrivate, ContentEncodings, DocType, SimpleBlock, TrackEntry,
        TrackNumber, TrackType, Tracks,
    };
    let mut tags = WebmIterator::new(
        Cursor::new(input),
        &[TrackEntry(Master::Start), BlockGroup(Master::Start)],
    );
    tags.set_max_allowable_tag_size(Some(input.len()));

    let mut is_webm = false;
    let mut audio_track = None;
    for tag in tags.by_ref() {
        match tag.map_err(|_| DecodeError::InvalidContainer)? {
            DocType(kind) => is_webm = kind == "webm",
            TrackEntry(Master::Full(fields))
                if fields.iter().any(|field| matches!(field, TrackType(2))) =>
            {
                if audio_track.is_some()
                    || fields
                        .iter()
                        .any(|field| matches!(field, ContentEncodings(_)))
                {
                    return Err(DecodeError::UnsupportedTrack);
                }
                if !fields
                    .iter()
                    .any(|field| matches!(field, CodecID(codec) if codec == "A_OPUS"))
                {
                    return Err(DecodeError::UnsupportedCodec);
                }
                let track = fields
                    .iter()
                    .find_map(|field| match field {
                        TrackNumber(number) => Some(*number),
                        _ => None,
                    })
                    .filter(|number| *number > 0)
                    .ok_or(DecodeError::UnsupportedTrack)?;
                let head = fields
                    .iter()
                    .find_map(|field| match field {
                        CodecPrivate(bytes) => Some(bytes.as_slice()),
                        _ => None,
                    })
                    .ok_or(DecodeError::InvalidOpusHead)?;
                audio_track = Some((track, parse_opus_head(head)?));
            }
            Tracks(Master::End) => break,
            _ => {}
        }
    }
    if !is_webm {
        return Err(DecodeError::InvalidContainer);
    }
    let (track_id, OpusHead { channels, pre_skip }) =
        audio_track.ok_or(DecodeError::NoAudioTrack)?;
    // Opus timestamps and pre-skip are in the 48 kHz clock, regardless of the input rate in OpusHead.
    let sample_rate = 48_000u32;
    let mut decoder = OpusDecoder::new(sample_rate as i32, channels)
        .map_err(|_| DecodeError::UnsupportedTrack)?;
    let mut mono = Vec::new();
    let mut decoded_frames: usize = 0;
    let mut remaining_pre_skip = pre_skip;
    // Opus packets carry at most 120 ms of 48 kHz audio per channel.
    let max_frames = 5_760;
    let mut buffer = vec![0.0f32; max_frames * channels];
    for tag in tags {
        let tag = tag.map_err(|_| DecodeError::DecodeFailed)?;
        let (bytes, padding_ns) = match &tag {
            SimpleBlock(bytes) => (bytes.as_slice(), 0),
            BlockGroup(Master::Full(fields)) => {
                let mut block = None;
                let mut padding = None;
                for field in fields {
                    match field {
                        MatroskaSpec::Block(bytes) if block.is_none() => {
                            block = Some(bytes.as_slice())
                        }
                        MatroskaSpec::DiscardPadding(ns) if padding.is_none() => {
                            padding = Some(*ns)
                        }
                        MatroskaSpec::Block(_) | MatroskaSpec::DiscardPadding(_) => {
                            return Err(DecodeError::InvalidContainer);
                        }
                        _ => {}
                    }
                }
                (
                    block.ok_or(DecodeError::InvalidContainer)?,
                    padding.unwrap_or(0),
                )
            }
            _ => continue,
        };
        let packet = read_capture_block(bytes)?;
        if packet.track != track_id {
            continue;
        }
        let frames = decoder
            .decode(packet.raw_frame_data(), max_frames, &mut buffer)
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
    Ok(DecodeResult { segments })
}

fn read_capture_block(bytes: &[u8]) -> Result<Block<'_>, DecodeError> {
    // The dependency indexes the timestamp and flags after reading the track VINT.
    let first = *bytes.first().ok_or(DecodeError::InvalidContainer)?;
    let track_bytes = first.leading_zeros() as usize + 1;
    if track_bytes > 8 || bytes.len() <= track_bytes + 3 {
        return Err(DecodeError::InvalidContainer);
    }
    let block = Block::try_from(bytes).map_err(|_| DecodeError::InvalidContainer)?;
    // shortcut: Capture fixtures use one packet per block, qualify lacing before widening input.
    if block.lacing.is_some() {
        return Err(DecodeError::UnsupportedTrack);
    }
    Ok(block)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_block_checks_container_header_and_lacing() {
        for truncated in [
            &[][..],
            &[0x81],
            &[0x81, 0],
            &[0x81, 0, 0],
            &[0x81, 0, 0, 0],
        ] {
            assert_eq!(
                read_capture_block(truncated).unwrap_err(),
                DecodeError::InvalidContainer
            );
        }
        assert_eq!(
            read_capture_block(&[0x81, 0, 0, 0x02, 0]).unwrap_err(),
            DecodeError::UnsupportedTrack
        );
    }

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
