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
