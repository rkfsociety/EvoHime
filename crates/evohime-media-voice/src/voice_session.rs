//! Portable voice-turn bounds shared across desktop and Android.
//! Microphones, ASR and audio playback remain platform adapters.

/// Maximum UTF-8 bytes accepted from a speech recognition adapter.
pub const MAX_INPUT_BYTES: usize = 16_000;
/// Maximum text characters passed to platform speech synthesis.
pub const MAX_OUTPUT_CHARS: usize = 2_500;

/// Validation failure for a voice turn.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum VoiceSessionError {
    /// The utterance is empty or outside the bounded voice contract.
    #[error("voice_text_out_of_bounds")]
    OutOfBounds,
}

/// Validates a final transcription before it enters the ordinary agent path.
/// An explicit system-assistant activation does not require the wake word.
pub fn prepare_input(text: &str) -> Result<String, VoiceSessionError> {
    let candidate = text.trim();
    if candidate.is_empty() || candidate.len() > MAX_INPUT_BYTES {
        return Err(VoiceSessionError::OutOfBounds);
    }
    Ok(candidate.to_owned())
}

/// Bounds a completed answer for a platform TTS adapter without cutting UTF-8.
pub fn prepare_output(text: &str) -> Result<String, VoiceSessionError> {
    let candidate = text.trim();
    if candidate.is_empty() {
        return Err(VoiceSessionError::OutOfBounds);
    }
    Ok(candidate.chars().take(MAX_OUTPUT_CHARS).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_empty_or_oversized_input() {
        assert_eq!(prepare_input("  "), Err(VoiceSessionError::OutOfBounds));
        assert_eq!(
            prepare_input(&"я".repeat(9000)),
            Err(VoiceSessionError::OutOfBounds)
        );
    }
    #[test]
    fn preserves_non_ascii_utterances() {
        assert_eq!(prepare_input("  Ева, привет  ").unwrap(), "Ева, привет");
        assert_eq!(prepare_input("  Hello  ").unwrap(), "Hello");
    }
    #[test]
    fn truncates_speech_at_unicode_boundaries() {
        let speech = format!("{}сохрани", "🙋".repeat(MAX_OUTPUT_CHARS));
        let result = prepare_output(&speech).unwrap();
        assert_eq!(result.chars().count(), MAX_OUTPUT_CHARS);
        assert!(result.ends_with('🙋'));
        assert!(prepare_output(" \n\t ").is_err());
    }
}
