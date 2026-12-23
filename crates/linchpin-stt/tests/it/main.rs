// Fixture provenance (tests/fixtures/aggregate.webm, sha256
// c6557447fea64b4a4499a7086edbe7b7ebf49535103e642ae79eadbed0d1f74c):
// synthetic Flite TTS pangram ("The quick brown fox jumps over the lazy
// dog."), recorded via headless Chrome MediaRecorder
// (`audio/webm;codecs=opus`, 48 kHz stereo, 64 kbps) in an isolated
// profile, no real microphone. Full evidence: REPORT.md in
// /home/romeshh/scratch/capture-chrome-fixture/speech/. ffmpeg decodes
// it to 2.94 s with one Opus packet-header warning.
use linchpin_stt::whisper::{decode_wav, resample_to_16k};
use linchpin_stt::{TestTranscriber, Transcriber};

#[test]
fn test_transcriber_reports_chunk_lengths_in_order() {
    let out = TestTranscriber
        .transcribe(&[vec![1, 2, 3], vec![4, 5], vec![]])
        .unwrap();
    assert_eq!(out, "3 2 0");
}

#[test]
fn test_transcriber_rejects_empty_input() {
    assert!(TestTranscriber.transcribe(&[]).is_err());
}

#[test]
fn decode_rejects_non_wav_input() {
    assert!(decode_wav(b"RIFF").is_err());
    assert!(decode_wav(&[]).is_err());
}

#[test]
fn resample_preserves_length_at_16k() {
    let samples: Vec<i16> = (0..160).collect();
    let f = resample_to_16k(16000, &samples);
    assert_eq!(f.len(), samples.len());
    assert!((f[80] - (80f32 / 32768.0)).abs() < 1e-6);
}

// Model smoke tests: run only when a caller supplies a model + WAV via
// env vars (never downloaded, never committed). Skipped otherwise.
#[cfg(feature = "webm")]
mod webm {
    use linchpin_stt::webm::{DecodeError, DecodeLimits, DemuxEof, decode_webm_opus};

    fn fixture() -> Vec<u8> {
        std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/aggregate.webm"
        ))
        .unwrap()
    }

    #[test]
    fn decodes_chrome_fixture_to_mono_16k_wav() {
        let result = decode_webm_opus(&fixture(), &DecodeLimits::default()).unwrap();
        // Known-good Chrome output ends without a clean cluster
        // terminator; that EOF fact must not be treated as an error.
        assert_eq!(result.demux_eof, DemuxEof::UnexpectedEofAfterPackets);
        let segments = &result.segments;
        assert_eq!(segments.len(), 1);
        let seg = &segments[0];
        assert!(seg.wav.starts_with(b"RIFF") && &seg.wav[8..12] == b"WAVE");
        let (rate, samples) = linchpin_stt::whisper::decode_wav(&seg.wav).unwrap();
        assert_eq!(rate, 16_000);
        assert_eq!(samples.len(), seg.sample_count);
        // Source phrase is 2.965 s; decoded fixture is ~2.94 s.
        assert!(
            (46_000..=48_000).contains(&samples.len()),
            "samples: {}",
            samples.len()
        );
        let rms = (samples.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>()
            / samples.len() as f64)
            .sqrt();
        assert!(rms > 100.0, "expected speech-level amplitude, rms {rms}");
    }

    #[test]
    fn segments_are_contiguous_and_bounded() {
        let limits = DecodeLimits {
            max_segment_samples: 16_000,
            ..DecodeLimits::default()
        };
        let result = decode_webm_opus(&fixture(), &limits).unwrap();
        let segments = &result.segments;
        assert!(segments.len() >= 2);
        let mut offset = 0;
        for seg in segments {
            assert_eq!(seg.start_sample, offset);
            assert!(seg.sample_count <= 16_000);
            let (_, samples) = linchpin_stt::whisper::decode_wav(&seg.wav).unwrap();
            assert_eq!(samples.len(), seg.sample_count);
            offset += seg.sample_count;
        }
        assert!((46_000..=48_000).contains(&offset), "total: {offset}");
    }

    #[test]
    fn hard_decoded_limit_fails_without_partial_output() {
        let limits = DecodeLimits {
            max_decoded_samples: 1_000,
            ..DecodeLimits::default()
        };
        assert_eq!(
            decode_webm_opus(&fixture(), &limits),
            Err(DecodeError::DecodedLimitExceeded)
        );
    }

    #[test]
    fn missing_final_chunk_decodes_shorter_without_error() {
        // missing-tail.webm (sha256 e40b8827f6cfd5324e8d2e62419dffcb4b904d86f7f2240f4b23076e8532e9b0)
        // is the same Chrome recording with the final Stop chunk
        // removed (chunks 00-04 only, 21124 bytes). It demuxes and
        // decodes, yielding ~2.57 s instead of 2.94 s: demux EOF
        // does not prove the final chunk was sent, so the caller
        // must gate on transport acknowledgement before decoding.
        let prefix = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/missing-tail.webm"
        ))
        .unwrap();
        let result = decode_webm_opus(&prefix, &DecodeLimits::default()).unwrap();
        let total: usize = result.segments.iter().map(|s| s.sample_count).sum();
        assert!((40_000..46_000).contains(&total), "prefix total: {total}");
        let complete = decode_webm_opus(&fixture(), &DecodeLimits::default()).unwrap();
        let complete_total: usize = complete.segments.iter().map(|s| s.sample_count).sum();
        assert!(total < complete_total);
    }

    #[test]
    fn malformed_payload_is_rejected() {
        assert_eq!(
            decode_webm_opus(b"garbage", &DecodeLimits::default()),
            Err(DecodeError::InvalidContainer)
        );
    }
}

#[cfg(feature = "candle")]
#[test]
fn candle_smoke_when_model_supplied() {
    let (Ok(dir), Ok(wav)) = (
        std::env::var("LINCHPIN_STT_CANDLE_DIR"),
        std::env::var("LINCHPIN_STT_WAV"),
    ) else {
        eprintln!("skipping candle smoke: LINCHPIN_STT_CANDLE_DIR / LINCHPIN_STT_WAV not set");
        return;
    };
    let bytes = std::fs::read(wav).unwrap();
    let out = linchpin_stt::candle_whisper::CandleTranscriber::new(dir.into())
        .transcribe(&[bytes])
        .unwrap();
    assert!(!out.trim().is_empty(), "transcript must not be empty");
}

#[cfg(feature = "whisper-rs")]
#[test]
fn whisper_rs_smoke_when_model_supplied() {
    let (Ok(model), Ok(wav)) = (
        std::env::var("LINCHPIN_STT_MODEL"),
        std::env::var("LINCHPIN_STT_WAV"),
    ) else {
        eprintln!("skipping whisper-rs smoke: LINCHPIN_STT_MODEL / LINCHPIN_STT_WAV not set");
        return;
    };
    let bytes = std::fs::read(wav).unwrap();
    let out = linchpin_stt::whisper::WhisperTranscriber::new(model.into())
        .transcribe(&[bytes])
        .unwrap();
    assert!(!out.trim().is_empty(), "transcript must not be empty");
}
