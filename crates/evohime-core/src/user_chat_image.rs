//! Bounded, explicitly selected JPEG attachment for a single portable user turn.
//! Only the binding is durable; the image itself must be supplied again for an explicit retry.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use evohime_model_gateway::providers::{ChatImage, ChatMessage, ChatRole};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Maximum normalized image byte length before base64 encoding.
pub const MAX_USER_IMAGE_BYTES: usize = 2 * 1024 * 1024;
/// Maximum normalized width or height.
pub const MAX_USER_IMAGE_DIMENSION: u16 = 2048;

/// Metadata of a user-selected image, without pixels or encoded image data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserImageBinding {
    sha256: String,
    mime_type: String,
    bytes: usize,
    width: u16,
    height: u16,
}

/// A transient image and its verified durable identity.
pub struct UserChatImage {
    binding: UserImageBinding,
    image: ChatImage,
}

impl UserChatImage {
    /// Validates normalized JPEG size, dimensions, and exact SHA-256.
    /// This is a bounded header check, not a full JPEG decoder.
    ///
    /// # Errors
    /// Rejects unsupported, invalid, oversized or digest-mismatched bytes.
    pub fn prepare(bytes: &[u8], mime: &str, expected_sha: &str) -> Result<Self, &'static str> {
        if mime != "image/jpeg" || bytes.len() > MAX_USER_IMAGE_BYTES {
            return Err("unsupported image format or size");
        }
        let (width, height) = jpeg_dimensions(bytes).ok_or("invalid JPEG header")?;
        if width == 0
            || height == 0
            || width > MAX_USER_IMAGE_DIMENSION
            || height > MAX_USER_IMAGE_DIMENSION
        {
            return Err("image dimensions exceed limit");
        }
        let sha256 = hex::encode(Sha256::digest(bytes));
        if expected_sha != sha256 {
            return Err("image digest mismatch");
        }
        Ok(Self {
            binding: UserImageBinding {
                sha256,
                mime_type: mime.into(),
                bytes: bytes.len(),
                width,
                height,
            },
            image: ChatImage {
                mime_type: mime.into(),
                data_base64: STANDARD.encode(bytes),
            },
        })
    }

    /// Safe image metadata to hash and persist as part of the accepted user turn.
    pub fn binding(&self) -> &UserImageBinding {
        &self.binding
    }

    /// Consumes the single-turn image, preventing accidental use as a history attachment.
    pub fn into_user_message(self, content: &str) -> ChatMessage {
        let mut message = ChatMessage::text(ChatRole::User, content);
        message.images.push(self.image);
        message
    }
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<(u16, u16)> {
    if !bytes.starts_with(&[0xff, 0xd8]) || !bytes.ends_with(&[0xff, 0xd9]) {
        return None;
    }
    let mut at = 2;
    let mut dimensions = None;
    while at < bytes.len() {
        if *bytes.get(at)? != 0xff {
            return None;
        }
        while bytes.get(at) == Some(&0xff) {
            at += 1;
        }
        let marker = *bytes.get(at)?;
        at += 1;
        if matches!(marker, 0x00 | 0xd8 | 0xd9 | 0xd0..=0xd7) {
            return None;
        }
        let length = usize::from(u16::from_be_bytes([*bytes.get(at)?, *bytes.get(at + 1)?]));
        let end = at.checked_add(length)?;
        if length < 2 || end > bytes.len().saturating_sub(2) {
            return None;
        }
        if matches!(marker, 0xc0 | 0xc2) {
            if length < 8 || dimensions.is_some() || *bytes.get(at + 2)? != 8 {
                return None;
            }
            let height = u16::from_be_bytes([*bytes.get(at + 3)?, *bytes.get(at + 4)?]);
            let width = u16::from_be_bytes([*bytes.get(at + 5)?, *bytes.get(at + 6)?]);
            let components = usize::from(*bytes.get(at + 7)?);
            if !matches!(components, 1 | 3) || length != 8 + 3 * components {
                return None;
            }
            dimensions = Some((width, height));
        } else if marker == 0xda {
            // Entropy-coded data is opaque to this metadata check.
            return if end < bytes.len().saturating_sub(2) {
                dimensions
            } else {
                None
            };
        } else if matches!(marker, 0xc1 | 0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            return None;
        }
        at = end;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    // Header-shaped fixture only: these tests do not claim decoded pixels.
    fn jpeg(width: u16, height: u16) -> Vec<u8> {
        let [w1, w2] = width.to_be_bytes();
        let [h1, h2] = height.to_be_bytes();
        vec![
            0xff, 0xd8, 0xff, 0xc0, 0, 11, 8, h1, h2, w1, w2, 1, 1, 0x11, 0, 0xff, 0xda, 0, 8, 1,
            1, 0, 0, 63, 0, 1, 0xff, 0xd9,
        ]
    }
    fn digest(bytes: &[u8]) -> String {
        hex::encode(Sha256::digest(bytes))
    }
    #[test]
    fn exact_binding_and_transient_message() {
        let bytes = jpeg(320, 240);
        let image = UserChatImage::prepare(&bytes, "image/jpeg", &digest(&bytes)).unwrap();
        let metadata = serde_json::to_value(image.binding()).unwrap();
        assert_eq!(metadata["width"], 320);
        assert_eq!(metadata["height"], 240);
        assert_eq!(metadata["sha256"], digest(&bytes));
        assert!(metadata.get("data_base64").is_none());
        let message = image.into_user_message("Посмотри фото");
        assert_eq!(message.content, "Посмотри фото");
        assert_eq!(message.images[0].data_base64, STANDARD.encode(bytes));
    }
    #[test]
    fn rejects_wrong_digest_type_size_and_dimensions() {
        let bytes = jpeg(320, 240);
        assert!(UserChatImage::prepare(&bytes, "image/jpeg", "wrong").is_err());
        assert!(UserChatImage::prepare(&bytes, "image/png", &digest(&bytes)).is_err());
        let large = vec![0; MAX_USER_IMAGE_BYTES + 1];
        assert!(UserChatImage::prepare(&large, "image/jpeg", "wrong").is_err());
        let wide = jpeg(MAX_USER_IMAGE_DIMENSION + 1, 200);
        assert!(UserChatImage::prepare(&wide, "image/jpeg", &digest(&wide)).is_err());
        assert!(
            UserChatImage::prepare(&bytes[..bytes.len() - 1], "image/jpeg", &digest(&bytes))
                .is_err()
        );
    }
}
