//! Прогон настоящего движка распознавания.
//!
//! Тест по умолчанию не выполняется: CI обязан быть зелёным без DLL и без
//! модели, а они весят сотни мегабайт и не лежат в репозитории. Ручной
//! прогон явно помечен как ignored; без фикстуры и ожидаемого текста он
//! завершится ошибкой, а не будет учтён как пройденный тест.
//!
//! ```text
//! $env:EVOHIME_LISTENER_TOOLS_DIR='C:\...\tools\listener'
//! $env:EVOHIME_LISTENER_ENGINE_FIXTURE='C:\...\utterance-16k-mono.wav'
//! $env:EVOHIME_LISTENER_ENGINE_EXPECTED_TEXT='ожидаемый текст записи'
//! cargo test -p evohime-listener --test engine_e2e real_engine_transcribes_a_fixture_when_enabled -- --ignored
//! ```
//!
//! Без переменных остаётся детерминированный путь на `FixtureEngine`: он
//! проверяет тот же контракт движка, не требуя ни файлов, ни микрофона.

#[cfg(windows)]
use evohime_listener::EngineUnavailable;
use evohime_listener::{EngineError, FixtureEngine, SpeechEngine};

#[cfg(windows)]
const FIXTURE: &str = "EVOHIME_LISTENER_ENGINE_FIXTURE";
#[cfg(windows)]
const EXPECTED_TEXT: &str = "EVOHIME_LISTENER_ENGINE_EXPECTED_TEXT";

#[test]
fn fixture_engine_satisfies_the_contract_without_any_runtime() {
    let mut engine = FixtureEngine::new(["одна фраза".to_owned()]);
    let recognition = engine.recognize(&[0.1; 16_000]).expect("fixture answers");
    assert_eq!(recognition.text, "одна фраза");
    assert_eq!(recognition.language, "und");
    assert_eq!(engine.version(), "fixture-v1");
    assert_eq!(
        engine.recognize(&[0.1; 16_000]),
        Err(EngineError::FixtureExhausted)
    );
}

#[cfg(windows)]
#[test]
#[ignore = "requires verified Windows whisper runtime, WAV and expected transcript"]
fn real_engine_transcribes_a_fixture_when_enabled() {
    use evohime_listener::engine::whisper_dll::WhisperDllEngine;
    use evohime_listener::tools_dir;

    let runtime = tools_dir::resolve(&tools_dir::ProcessEnv)
        .expect("EVOHIME_LISTENER_TOOLS_DIR must point at a verified runtime");
    let mut engine = WhisperDllEngine::open(&runtime).expect("whisper runtime loads");
    assert!(engine.version().starts_with(&runtime.manifest.version));

    let fixture = std::env::var_os(FIXTURE)
        .unwrap_or_else(|| panic!("{FIXTURE} must point at a 16 kHz mono WAV"));
    let samples = read_wav_mono_16k(std::path::Path::new(&fixture));
    let expected = std::env::var(EXPECTED_TEXT).expect("expected transcript is required");
    assert!(
        !expected.trim().is_empty(),
        "expected transcript must not be empty"
    );
    let recognition = engine.recognize(&samples).expect("engine transcribes");
    assert_eq!(recognition.text.trim(), expected.trim());
    assert!(recognition.duration_ms > 0);
}

/// Отсутствие рантайма — это код, а не паника и не пустая строка.
#[cfg(windows)]
#[test]
fn a_missing_runtime_reports_a_code() {
    use evohime_listener::tools_dir;
    let missing = std::env::temp_dir().join(format!(
        "evohime-listener-e2e-missing-{}",
        uuid::Uuid::new_v4()
    ));
    assert!(!missing.exists());
    assert_eq!(
        tools_dir::resolve_in(&[missing]).err(),
        Some(EngineUnavailable::ToolsDirMissing)
    );
}

/// Минимальный разбор PCM-WAV: тесту нужен именно 16 кГц моно, любой другой
/// формат — ошибка фикстуры, а не повод молча ресемплить.
#[cfg(windows)]
fn read_wav_mono_16k(path: &std::path::Path) -> Vec<f32> {
    let bytes = std::fs::read(path).expect("fixture is readable");
    assert!(bytes.len() > 44, "fixture is not a WAV file");
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"WAVE");
    let channels = u16::from_le_bytes([bytes[22], bytes[23]]);
    let sample_rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    let bits = u16::from_le_bytes([bytes[34], bytes[35]]);
    assert_eq!(channels, 1, "fixture must be mono");
    assert_eq!(sample_rate, 16_000, "fixture must be 16 kHz");
    assert_eq!(bits, 16, "fixture must be 16-bit PCM");
    bytes[44..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| i16::from_le_bytes(*pair) as f32 / i16::MAX as f32)
        .collect()
}
