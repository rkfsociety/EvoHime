//! Core-owned image-generation contracts and bounded output validation.
//!
//! Prompts and provider bytes stay ephemeral. Durable rows store request hashes,
//! route/capability snapshots and verified ArtifactStore references only.
//!
//! Image bytes are exchanged with `evohime-media-voice` out of band: a
//! contract frame is capped at `1 MiB`, while one accepted picture may be
//! `8 MiB`, so encoding them into the JSON payload could never work. Core
//! creates a private spool directory per invocation, writes the inputs there,
//! passes [`evohime_service_contract::spool::SpoolBlobRef`] descriptors and
//! reads the validated outputs back from the same directory before it is
//! removed.

use evohime_model_gateway::provider_contract::ImageOutputOperation;
use evohime_service_contract::spool::{write_spool_blob, SpoolBlobRef, MAX_SPOOL_BLOBS};
use sha2::{Digest, Sha256};

/// Current Core image-generation contract version.
pub const CONTRACT_VERSION: &str = "core-image-generation/v1";
/// Maximum UTF-8 bytes in a prompt accepted by Core.
pub const MAX_PROMPT_BYTES: usize = 8 * 1024;
/// Maximum input image count.
pub const MAX_INPUT_IMAGES: usize = 4;
/// Maximum aggregate encoded input bytes.
pub const MAX_INPUT_BYTES: usize = 16 * 1024 * 1024;
/// Maximum encoded provider response per image.
pub const MAX_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
/// Maximum image bytes returned to the renderer per authenticated IPC response.
pub const ARTIFACT_READ_CHUNK_BYTES: usize = 128 * 1024;
/// Maximum image bytes retained briefly while the renderer reads chunks.
const MAX_ARTIFACT_READ_CACHE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum lifetime of an incomplete renderer read cache entry.
const ARTIFACT_READ_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(5 * 60);
/// Maximum aggregate encoded provider response per request.
pub const MAX_TOTAL_OUTPUT_BYTES: usize = MAX_OUTPUT_BYTES * 4;
/// Maximum provider execution deadline accepted by Core.
pub const MAX_PROVIDER_DEADLINE_MS: u64 = 120_000;
/// Maximum output count per request.
pub const MAX_OUTPUT_COUNT: u8 = 4;
/// Maximum output width or height.
pub const MAX_DIMENSION: u32 = 4096;
/// Maximum decoded output pixel count.
pub const MAX_PIXELS: u64 = 16 * 1024 * 1024;
/// Maximum decoded RGBA bytes allocated during validation.
pub const MAX_DECODED_BYTES: usize = 64 * 1024 * 1024;
/// Stable ArtifactStore binary content kind.
pub const ARTIFACT_KIND: &str = "generated_image";
/// Frame budget available to an inline (legacy, spool-less) service payload.
///
/// A frame carries the whole JSON request, so the base64 images must fit inside
/// [`evohime_service_contract::MAX_SERVICE_FRAME_BYTES`] together with the
/// prompt and routing fields; the remainder is reserved for that envelope.
const MAX_SERVICE_FRAME_BYTES_FOR_LEGACY: usize =
    evohime_service_contract::MAX_SERVICE_FRAME_BYTES - 8 * 1024;

/// MIME type accepted after byte-signature and platform decoder validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageMimeType {
    /// PNG encoded image.
    Png,
    /// JPEG encoded image.
    Jpeg,
}

impl ImageMimeType {
    /// Returns the canonical MIME type for IPC and artifact metadata.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "image/png" => Some(Self::Png),
            "image/jpeg" => Some(Self::Jpeg),
            _ => None,
        }
    }
}

/// Validated metadata and original encoded bytes for one provider image.
pub struct ValidatedImage {
    /// Canonical MIME type verified against the decoded container.
    pub mime_type: ImageMimeType,
    /// Decoded width in pixels.
    pub width: u32,
    /// Decoded height in pixels.
    pub height: u32,
    /// SHA-256 digest over the original encoded bytes.
    pub sha256: String,
    /// Original encoded image bytes, held only until ArtifactStore publication.
    pub bytes: Vec<u8>,
}

/// One provider output already validated by `evohime-media-voice` and decoded
/// from its service response; kept separate from [`ValidatedImage`] until
/// Core-side bounds and metadata checks pass.
struct ServiceValidatedOutput {
    /// Provider-declared output MIME type; re-checked against the request.
    mime_type: String,
    /// Provider-decoded width in pixels; re-checked against the request.
    width: u32,
    /// Provider-decoded height in pixels; re-checked against the request.
    height: u32,
    /// Original encoded image bytes, held only until ArtifactStore publication.
    bytes: Vec<u8>,
}

/// Одноразовый каталог обмена байтами с `evohime-media-voice`.
///
/// Кадр контракта ограничен `1 МиБ`, а одно принятое изображение — `8 МиБ`,
/// поэтому картинки передаются файлами: каталог принадлежит ровно одному
/// вызову и удаляется при уничтожении значения. На Windows DACL каталога
/// делается owner-only, чтобы содержимое не стало доступно шире данных ядра.
pub(crate) struct MediaSpool {
    directory: std::path::PathBuf,
    counter: std::sync::atomic::AtomicUsize,
}

impl MediaSpool {
    /// Создаёт пустой каталог вызова и закрывает к нему доступ для всех, кроме владельца.
    fn create(root: &std::path::Path) -> Result<Self, ImageValidationError> {
        if std::fs::create_dir_all(root).is_err() {
            return Err(ImageValidationError::DecoderUnavailable);
        }
        // Сервис принимает только абсолютный путь: относительный он трактовал
        // бы от своего рабочего каталога.
        let root =
            std::fs::canonicalize(root).map_err(|_| ImageValidationError::DecoderUnavailable)?;
        #[cfg(windows)]
        {
            if evohime_desktop_ipc::windows_security::harden_directory_owner_only(&root).is_err() {
                return Err(ImageValidationError::DecoderUnavailable);
            }
        }
        let unique = format!(
            "invoke-{}-{}-{}",
            std::process::id(),
            image_now_ms(),
            uuid::Uuid::now_v7()
        );
        let directory = root.join(unique);
        if std::fs::create_dir(&directory).is_err() {
            return Err(ImageValidationError::DecoderUnavailable);
        }
        Ok(Self {
            directory,
            counter: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    /// Абсолютный путь каталога, который уходит сервису.
    fn path(&self) -> &std::path::Path {
        &self.directory
    }

    /// Кладёт байты в каталог и возвращает ссылку для кадра.
    fn write(&self, bytes: &[u8]) -> Result<SpoolBlobRef, ImageValidationError> {
        let index = self
            .counter
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if index >= MAX_SPOOL_BLOBS {
            return Err(ImageValidationError::LimitExceeded);
        }
        write_spool_blob(&self.directory, &format!("input-{index}.image"), bytes)
            .map_err(|_| ImageValidationError::DecodeFailed)
    }

    /// Читает и проверяет один результат сервиса.
    fn read(&self, reference: &SpoolBlobRef) -> Result<Vec<u8>, ImageValidationError> {
        evohime_service_contract::spool::read_spool_blob(&self.directory, reference)
            .map_err(|_| ImageValidationError::DecodeFailed)
    }
}

impl Drop for MediaSpool {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

/// Удаляет каталоги обмена, оставшиеся от прерванных исполнений.
///
/// Каталог живёт только на время одного вызова, поэтому при штатном
/// завершении его удаляет `MediaSpool`; после аварии или остановки Core он
/// остался бы на диске вместе с картинками. Возраст ограничен: свежий каталог
/// может принадлежать параллельно работающему исполнению.
pub fn prune_media_spool(older_than: std::time::Duration) {
    let root = crate::paths::get_data_directory()
        .join("runtime")
        .join("media-spool");
    let Ok(entries) = std::fs::read_dir(&root) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_dir() {
            continue;
        }
        let stale = metadata
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > older_than);
        if stale {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Typed refusal from Core-side image validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageValidationError {
    /// Request or output exceeds a byte or dimension bound.
    LimitExceeded,
    /// Declared MIME does not match an allow-listed image container.
    MimeMismatch,
    /// Input bytes do not contain a supported PNG or JPEG signature.
    InvalidSignature,
    /// Native decoder could not validate the complete image.
    DecodeFailed,
    /// Current operating system has no supported image decoder.
    DecoderUnavailable,
    /// Decoded dimensions or output allocation exceed the pixel bound.
    DimensionsExceeded,
}

#[cfg(test)]
/// Validates a provider image by declared MIME, byte signature, and bounds (unit test helper).
pub fn validate_output(
    declared_mime: &str,
    bytes: Vec<u8>,
) -> Result<ValidatedImage, ImageValidationError> {
    validate_header(declared_mime, &bytes)?;
    Err(ImageValidationError::DecoderUnavailable)
}

fn validate_header(
    declared_mime: &str,
    bytes: &[u8],
) -> Result<ImageMimeType, ImageValidationError> {
    if bytes.is_empty() || bytes.len() > MAX_OUTPUT_BYTES {
        return Err(ImageValidationError::LimitExceeded);
    }
    let mime = ImageMimeType::parse(declared_mime).ok_or(ImageValidationError::MimeMismatch)?;
    if signature_mime(bytes) != Some(mime) {
        return Err(ImageValidationError::InvalidSignature);
    }
    Ok(mime)
}

fn signature_mime(bytes: &[u8]) -> Option<ImageMimeType> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(ImageMimeType::Png)
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some(ImageMimeType::Jpeg)
    } else {
        None
    }
}

/// Bounded request metadata used to compute a privacy-preserving request digest.
pub struct ImageRequestHashInput<'a> {
    /// Image operation.
    pub operation: ImageOutputOperation,
    /// Raw prompt, hashed before it enters request metadata.
    pub prompt: &'a str,
    /// Requested output width.
    pub width: u32,
    /// Requested output height.
    pub height: u32,
    /// Number of output images.
    pub count: u8,
    /// Requested MIME type.
    pub mime_type: &'a str,
    /// Maximum provider deadline.
    pub deadline_ms: u64,
    /// Ordered hashes of input images.
    pub input_hashes: &'a [String],
    /// Optional mask image hash.
    pub mask_hash: Option<&'a str>,
    /// Optional workspace policy hash.
    pub workspace_hash: Option<&'a str>,
}

/// Computes a deterministic digest over a request without persisting prompt or image bytes.
pub fn request_hash(input: ImageRequestHashInput<'_>) -> Result<String, ImageValidationError> {
    let ImageRequestHashInput {
        operation,
        prompt,
        width,
        height,
        count,
        mime_type,
        deadline_ms,
        input_hashes,
        mask_hash,
        workspace_hash,
    } = input;
    let auto_size = width == 0 && height == 0;
    if prompt.trim().is_empty()
        || prompt.len() > MAX_PROMPT_BYTES
        || ((width == 0) != (height == 0))
        || width > MAX_DIMENSION
        || height > MAX_DIMENSION
        || (!auto_size && u64::from(width).saturating_mul(u64::from(height)) > MAX_PIXELS)
        || count == 0
        || count > MAX_OUTPUT_COUNT
        || !(1..=MAX_PROVIDER_DEADLINE_MS).contains(&deadline_ms)
        || ImageMimeType::parse(mime_type).is_none()
        || input_hashes.len() > MAX_INPUT_IMAGES
        || input_hashes
            .iter()
            .any(|hash| hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
        || mask_hash.is_some_and(|hash| {
            hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
        || workspace_hash.is_some_and(|hash| {
            hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
        || (operation == ImageOutputOperation::Generate
            && (!input_hashes.is_empty() || mask_hash.is_some()))
        || (operation == ImageOutputOperation::Edit
            && (input_hashes.len() != 1 || mask_hash.is_some()))
        || (operation == ImageOutputOperation::MaskEdit
            && (input_hashes.len() != 1 || mask_hash.is_none()))
    {
        return Err(ImageValidationError::LimitExceeded);
    }
    #[derive(serde::Serialize)]
    struct Request<'a> {
        version: &'static str,
        operation: ImageOutputOperation,
        prompt_hash: String,
        width: u32,
        height: u32,
        count: u8,
        mime_type: &'a str,
        deadline_ms: u64,
        input_hashes: &'a [String],
        mask_hash: Option<&'a str>,
        workspace_hash: Option<&'a str>,
    }
    let canonical = serde_json::to_vec(&Request {
        version: CONTRACT_VERSION,
        operation,
        prompt_hash: hex::encode(Sha256::digest(prompt.as_bytes())),
        width,
        height,
        count,
        mime_type,
        deadline_ms,
        input_hashes,
        mask_hash,
        workspace_hash,
    })
    .map_err(|_| ImageValidationError::DecodeFailed)?;
    Ok(hex::encode(Sha256::digest(canonical)))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestImageProvider {
        png: Vec<u8>,
        calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        input_image_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl evohime_model_gateway::providers::ModelProvider for TestImageProvider {
        fn kind(&self) -> evohime_model_gateway::providers::ProviderKind {
            evohime_model_gateway::providers::ProviderKind::Mock
        }

        fn model_name(&self) -> &str {
            "test-image-provider"
        }

        fn base_url(&self) -> &str {
            "mock://image"
        }

        fn image_output_capability(
            &self,
        ) -> Option<evohime_model_gateway::provider_contract::ImageOutputCapability> {
            Some(
                evohime_model_gateway::provider_contract::ImageOutputCapability {
                    schema_version: "image-output-capability/v1".into(),
                    provenance: "core-image-generation-test".into(),
                    capability_epoch: 1,
                    operations: vec![ImageOutputOperation::Generate, ImageOutputOperation::Edit],
                    mime_types: vec!["image/png".into()],
                    privacy_boundary: evohime_model_gateway::PrivacyClass::Restricted,
                    execution_class:
                        evohime_model_gateway::provider_contract::ExecutionClass::Local,
                    max_bytes: 1024,
                    max_width: 1,
                    max_height: 1,
                    max_pixels: 1,
                    max_outputs: 1,
                },
            )
        }

        fn image_output_models(
            &self,
        ) -> evohime_model_gateway::providers::ImageOutputCatalogFuture<'_> {
            Box::pin(async {
                Ok(vec![evohime_model_gateway::ImageOutputModel {
                    id: "test-image-provider".into(),
                    name: Some("Test image model".into()),
                    supported_parameters: vec![],
                    capability: evohime_model_gateway::provider_contract::ImageOutputCapability {
                        schema_version: "image-output-capability/v1".into(),
                        provenance: "core-image-generation-test".into(),
                        capability_epoch: 1,
                        operations: vec![
                            ImageOutputOperation::Generate,
                            ImageOutputOperation::Edit,
                        ],
                        mime_types: vec!["image/png".into()],
                        privacy_boundary: evohime_model_gateway::PrivacyClass::Restricted,
                        execution_class:
                            evohime_model_gateway::provider_contract::ExecutionClass::Local,
                        max_bytes: 1024,
                        max_width: 1,
                        max_height: 1,
                        max_pixels: 1,
                        max_outputs: 1,
                    },
                }])
            })
        }

        fn generate_image<'a>(
            &'a self,
            request: evohime_model_gateway::provider_contract::ImageProviderRequest,
        ) -> evohime_model_gateway::ImageOutputFuture<'a> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.input_image_calls.fetch_add(
                request.input_images.len(),
                std::sync::atomic::Ordering::SeqCst,
            );
            Box::pin(async move {
                Ok(vec![evohime_model_gateway::ProviderImageOutput {
                    mime_type: "image/png".into(),
                    bytes: self.png.clone(),
                }])
            })
        }

        fn stream_chat(
            &self,
            _messages: &[evohime_model_gateway::providers::ChatMessage],
        ) -> evohime_model_gateway::providers::TokenStream {
            Box::pin(futures_util::stream::empty::<
                Result<
                    evohime_model_gateway::tools::ChatStreamItem,
                    evohime_model_gateway::providers::ProviderError,
                >,
            >())
        }
    }

    /// Мок `media-voice`, который ведёт себя как настоящий сервис: читает входы
    /// из спула, пишет туда же результаты и никогда не кладёт байты в кадр.
    struct MockMediaVoiceTransport {
        png: Vec<u8>,
        calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        input_image_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl crate::module_registry::ServiceTransport for MockMediaVoiceTransport {
        fn send(
            &self,
            request: evohime_service_contract::ServiceRequest,
        ) -> crate::module_registry::ServiceFuture<
            '_,
            Result<
                evohime_service_contract::ServiceResponse,
                evohime_service_contract::ServiceContractError,
            >,
        > {
            Box::pin(async move {
                match request {
                    evohime_service_contract::ServiceRequest::Invoke {
                        request_id,
                        capability,
                        payload,
                        ..
                    } if capability == "media.validate_image" => {
                        // Мок принимает оба способа доставки, как настоящий сервис.
                        let bytes = match payload.get("blob") {
                            Some(value) => {
                                let blob: evohime_service_contract::spool::SpoolBlobRef =
                                    serde_json::from_value(value.clone())
                                        .expect("blob ref decodes");
                                let spool_dir = payload
                                    .get("spool_dir")
                                    .and_then(serde_json::Value::as_str)
                                    .expect("spool_dir is passed out of band");
                                evohime_service_contract::spool::read_spool_blob(
                                    std::path::Path::new(spool_dir),
                                    &blob,
                                )
                                .expect("spooled input is readable")
                            }
                            None => {
                                use base64::Engine;
                                let encoded = payload
                                    .get("bytes_base64")
                                    .and_then(serde_json::Value::as_str)
                                    .expect("legacy inline bytes");
                                base64::engine::general_purpose::STANDARD
                                    .decode(encoded)
                                    .expect("legacy inline bytes decode")
                            }
                        };
                        Ok(evohime_service_contract::ServiceResponse::InvokeResult {
                            request_id,
                            payload: serde_json::json!({
                                "mime_type": "image/png",
                                "width": 1,
                                "height": 1,
                                "sha256": evohime_service_contract::spool::spool_sha256_hex(&bytes),
                            }),
                        })
                    }
                    evohime_service_contract::ServiceRequest::Invoke {
                        request_id,
                        capability,
                        payload,
                        ..
                    } if capability == "media.generate_image" => {
                        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let inputs = payload
                            .get("input_images")
                            .and_then(serde_json::Value::as_array)
                            .map(|items| items.len())
                            .unwrap_or(0);
                        let mask = usize::from(
                            payload
                                .get("mask_image")
                                .map(serde_json::Value::is_object)
                                .unwrap_or(false),
                        );
                        self.input_image_calls
                            .fetch_add(inputs + mask, std::sync::atomic::Ordering::SeqCst);
                        match payload.get("spool_dir").and_then(serde_json::Value::as_str) {
                            Some(spool_dir) => {
                                assert!(payload.get("input_images").is_none_or(|images| {
                                    images.as_array().is_none_or(|items| {
                                        items.iter().all(|item| {
                                            item.get("blob").is_some()
                                                && item.get("bytes_base64").is_none()
                                        })
                                    })
                                }));
                                let blob = evohime_service_contract::spool::write_spool_blob(
                                    std::path::Path::new(spool_dir),
                                    "output-0.image",
                                    &self.png,
                                )
                                .expect("spooled output is written");
                                Ok(evohime_service_contract::ServiceResponse::InvokeResult {
                                    request_id,
                                    payload: serde_json::json!({
                                        "outputs": [{
                                            "mime_type": "image/png",
                                            "width": 1,
                                            "height": 1,
                                            "blob": blob,
                                        }],
                                    }),
                                })
                            }
                            None => {
                                use base64::Engine;
                                Ok(evohime_service_contract::ServiceResponse::InvokeResult {
                                    request_id,
                                    payload: serde_json::json!({
                                        "outputs": [{
                                            "mime_type": "image/png",
                                            "width": 1,
                                            "height": 1,
                                            "bytes_base64": base64::engine::general_purpose::STANDARD
                                                .encode(&self.png),
                                        }],
                                    }),
                                })
                            }
                        }
                    }
                    _ => Ok(evohime_service_contract::ServiceResponse::Pong {
                        contract_version: evohime_service_contract::SERVICE_CONTRACT_VERSION,
                    }),
                }
            })
        }
    }

    fn media_voice_registry(
        png: Vec<u8>,
        calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        input_image_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) -> crate::module_registry::ModuleRegistry {
        media_voice_registry_with_schema(png, calls, input_image_calls, true)
    }

    /// Тот же мок, но с выбором объявленной схемы: `spool_advertised = false`
    /// воспроизводит старый сервис, который спул ещё не умеет.
    fn media_voice_registry_with_schema(
        png: Vec<u8>,
        calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        input_image_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        spool_advertised: bool,
    ) -> crate::module_registry::ModuleRegistry {
        let schema = || {
            if spool_advertised {
                serde_json::json!({
                    "type": "object",
                    "properties": { "spool_dir": { "type": "string" } }
                })
            } else {
                serde_json::json!({ "type": "object" })
            }
        };
        let registry = crate::module_registry::ModuleRegistry::new();
        let descriptor = evohime_service_contract::ServiceDescriptor {
            service_id: "media-voice".to_owned(),
            version: "0.0.4".to_owned(),
            contract_version: evohime_service_contract::SERVICE_CONTRACT_VERSION,
            capabilities: vec![
                evohime_service_contract::ServiceCapabilityDescriptor {
                    name: "media.validate_image".to_owned(),
                    description: "Mock validate_image".to_owned(),
                    input_schema: schema(),
                    required_permissions: vec!["media.read".to_owned()],
                    supports_streaming: false,
                },
                evohime_service_contract::ServiceCapabilityDescriptor {
                    name: "media.generate_image".to_owned(),
                    description: "Mock generate_image".to_owned(),
                    input_schema: schema(),
                    required_permissions: vec!["media.generate".to_owned()],
                    supports_streaming: false,
                },
            ],
        };
        registry
            .register(
                descriptor,
                std::sync::Arc::new(MockMediaVoiceTransport {
                    png,
                    calls,
                    input_image_calls,
                }),
            )
            .expect("mock media-voice registers");
        registry
    }

    /// Картинка, чей base64-вид не влезал бы в кадр контракта.
    fn oversized_png_payload() -> Vec<u8> {
        let size = 2 * evohime_service_contract::MAX_SERVICE_FRAME_BYTES;
        let mut bytes = vec![0x5a_u8; size];
        bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        bytes
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn generated_png_is_decoded_published_and_projected_as_metadata() {
        use base64::Engine;

        let path = std::env::temp_dir().join(format!(
            "evohime-image-publication-{}.db",
            uuid::Uuid::now_v7()
        ));
        let journal = crate::EventJournal::open(&path).expect("journal opens");
        let png = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADUlEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC")
            .expect("test PNG decodes from base64");
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let input_image_calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let gateway = std::sync::Arc::new(evohime_model_gateway::ModelGateway::from_provider(
            std::sync::Arc::new(TestImageProvider {
                png: png.clone(),
                calls: calls.clone(),
                input_image_calls: input_image_calls.clone(),
            }),
        ));
        let spool_root =
            std::env::temp_dir().join(format!("evohime-image-spool-{}", uuid::Uuid::now_v7()));
        let runtime = ImageGenerationRuntime::new(journal.clone(), gateway.clone())
            .with_spool_root(&spool_root)
            .with_module_registry(media_voice_registry(
                png.clone(),
                calls.clone(),
                input_image_calls.clone(),
            ));
        let projection = runtime
            .start(
                "client-image-test",
                ImageGenerationRequest {
                    job_id: "image-job-success".into(),
                    idempotency_key: "image-job-success".into(),
                    route_id: String::new(),
                    model_id: "test-image-provider".into(),
                    allow_cloud: false,
                    operation: ImageOutputOperation::Generate,
                    prompt: "a single pixel".into(),
                    width: 1,
                    height: 1,
                    count: 1,
                    mime_type: "image/png".into(),
                    deadline_ms: None,
                    input_images: Vec::new(),
                    mask_image: None,
                },
            )
            .await
            .expect("image job completes");
        assert_eq!(projection.state, "completed");
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            input_image_calls.load(std::sync::atomic::Ordering::SeqCst),
            0
        );
        let metadata = projection.result_json.expect("result metadata exists");
        let artifact = metadata["artifacts"][0].clone();
        let locator = artifact["locator"]
            .as_str()
            .expect("artifact locator exists");
        assert_eq!(artifact["mime_type"], "image/png");
        assert_eq!(artifact["width"], 1);
        assert_eq!(artifact["height"], 1);
        let database = journal.database().lock().await;
        let store =
            evohime_local_storage::domains::workflow::ArtifactStore::new(database.connection());
        let stored = store
            .read_bytes(
                locator,
                "client-image-test",
                &[],
                ARTIFACT_KIND,
                image_now_ms(),
            )
            .expect("published artifact is owner-readable");
        assert_eq!(stored, png);
        assert!(!String::from_utf8_lossy(&projection.snapshot_json).contains("single pixel"));
        drop(database);
        let edited = runtime
            .start(
                "client-image-test",
                ImageGenerationRequest {
                    job_id: "image-job-edit".into(),
                    idempotency_key: "image-job-edit".into(),
                    route_id: String::new(),
                    model_id: "test-image-provider".into(),
                    allow_cloud: false,
                    operation: ImageOutputOperation::Edit,
                    prompt: "make the pixel blue".into(),
                    width: 1,
                    height: 1,
                    count: 1,
                    mime_type: "image/png".into(),
                    deadline_ms: None,
                    input_images: vec![ImageArtifactInput {
                        locator: locator.into(),
                        mime_type: "image/png".into(),
                        artifact_kind: ARTIFACT_KIND.into(),
                    }],
                    mask_image: None,
                },
            )
            .await
            .expect("existing owner artifact is edited");
        assert_eq!(edited.state, "completed");
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(
            input_image_calls.load(std::sync::atomic::Ordering::SeqCst),
            1
        );
        let content_hash = artifact["content_hash"]
            .as_str()
            .expect("artifact content hash exists");
        let database = journal.database().lock().await;
        database
            .connection()
            .execute(
                "UPDATE task_artifacts SET content=?1 WHERE content_hash=?2",
                rusqlite::params![b"corrupt".as_slice(), content_hash],
            )
            .expect("test corrupts the stored artifact");
        drop(database);
        let restarted_runtime = ImageGenerationRuntime::new(journal.clone(), gateway);
        let recovered = restarted_runtime
            .get_job("client-image-test", "image-job-success")
            .await
            .expect("job is read after restart")
            .expect("job remains visible to owner");
        assert_eq!(recovered.state, "failed");
        assert_eq!(
            recovered.error_code.as_deref(),
            Some("published_artifact_integrity_failed")
        );
        drop(restarted_runtime);
        drop(runtime);
        drop(journal);
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_dir_all(&spool_root);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn cancellation_before_dispatch_persists_terminal_job_without_provider_call() {
        use base64::Engine;

        let path =
            std::env::temp_dir().join(format!("evohime-image-cancel-{}.db", uuid::Uuid::now_v7()));
        let journal = crate::EventJournal::open(&path).expect("journal opens");
        let png = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADUlEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC")
            .expect("test PNG decodes from base64");
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let runtime = ImageGenerationRuntime::new(
            journal.clone(),
            std::sync::Arc::new(evohime_model_gateway::ModelGateway::from_provider(
                std::sync::Arc::new(TestImageProvider {
                    png,
                    calls: calls.clone(),
                    input_image_calls: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                }),
            )),
        );
        runtime
            .reserve_job("image-job-cancel", "client-image-test")
            .expect("job reservation succeeds");
        assert!(runtime
            .cancel_job("client-image-test", "image-job-cancel")
            .await
            .expect("early cancellation succeeds"));
        let projection = runtime
            .start_with_permit(
                "client-image-test",
                ImageGenerationRequest {
                    job_id: "image-job-cancel".into(),
                    idempotency_key: "image-job-cancel".into(),
                    route_id: String::new(),
                    model_id: "test-image-provider".into(),
                    allow_cloud: false,
                    operation: ImageOutputOperation::Generate,
                    prompt: "cancel this request".into(),
                    width: 1,
                    height: 1,
                    count: 1,
                    mime_type: "image/png".into(),
                    deadline_ms: None,
                    input_images: Vec::new(),
                    mask_image: None,
                },
                runtime.try_reserve_slot().expect("worker slot available"),
            )
            .await
            .expect("cancelled job remains queryable");
        assert_eq!(projection.state, "cancelled");
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        drop(runtime);
        drop(journal);
        let _ = std::fs::remove_file(path);
    }

    /// Входное изображение крупнее кадра контракта (1 МиБ) обязано доезжать до
    /// сервиса через спул: раньше base64-полезная нагрузка не проходила
    /// `encode_frame`, и заявка падала с `input_decode_failed`.
    #[cfg(windows)]
    #[tokio::test]
    async fn oversized_input_image_crosses_the_service_frame_through_the_spool() {
        let path = std::env::temp_dir().join(format!(
            "evohime-image-spool-input-{}.db",
            uuid::Uuid::now_v7()
        ));
        let journal = crate::EventJournal::open(&path).expect("journal opens");
        let png = oversized_png_payload();
        assert!(
            png.len() > evohime_service_contract::MAX_SERVICE_FRAME_BYTES,
            "the input must exceed one contract frame"
        );
        let spool_root = std::env::temp_dir().join(format!(
            "evohime-image-spool-input-{}",
            uuid::Uuid::now_v7()
        ));
        // Сначала публикуем крупный вход как артефакт, затем просим Edit.
        // Провайдер возвращает маленький валидный PNG, а вход обязан быть
        // крупным: проверяется именно путь передачи входных байтов.
        let output_png = {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD
                .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADUlEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC")
                .expect("test PNG decodes from base64")
        };
        let admin = ImageGenerationRuntime::new(
            journal.clone(),
            std::sync::Arc::new(evohime_model_gateway::ModelGateway::from_provider(
                std::sync::Arc::new(TestImageProvider {
                    png: output_png.clone(),
                    calls: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                    input_image_calls: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                }),
            )),
        )
        .with_module_registry(media_voice_registry(
            output_png,
            std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        ))
        .with_spool_root(&spool_root);
        let locator = {
            let database = journal.database().lock().await;
            let store =
                evohime_local_storage::domains::workflow::ArtifactStore::new(database.connection());
            store
                .offload_bytes(
                    "image_input",
                    "client-spool-test",
                    "client-spool-test",
                    &png,
                    evohime_context_budget::item::Privacy::Workspace,
                    image_now_ms(),
                )
                .expect("input artifact is published")
                .reference
                .locator
        };
        let projection = admin
            .start(
                "client-spool-test",
                ImageGenerationRequest {
                    job_id: "image-job-spool".into(),
                    idempotency_key: "image-job-spool".into(),
                    route_id: String::new(),
                    model_id: "test-image-provider".into(),
                    allow_cloud: false,
                    operation: ImageOutputOperation::Edit,
                    prompt: "make it blue".into(),
                    width: 1,
                    height: 1,
                    count: 1,
                    mime_type: "image/png".into(),
                    deadline_ms: None,
                    input_images: vec![ImageArtifactInput {
                        locator,
                        mime_type: "image/png".into(),
                        artifact_kind: "image_input".into(),
                    }],
                    mask_image: None,
                },
            )
            .await
            .expect("a multi-megabyte input must not be rejected by the frame size");
        assert_eq!(projection.state, "completed");
        drop(admin);
        drop(journal);
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_dir_all(&spool_root);
    }

    /// Новый Core обязан работать со старым `media-voice`, который спул ещё не
    /// объявляет: модули обновляются независимо, и «обновить сервис раньше
    /// ядра» не должно ломать создание картинок.
    #[cfg(windows)]
    #[tokio::test]
    async fn legacy_service_without_spool_still_generates() {
        let path =
            std::env::temp_dir().join(format!("evohime-image-legacy-{}.db", uuid::Uuid::now_v7()));
        let journal = crate::EventJournal::open(&path).expect("journal opens");
        use base64::Engine;
        let png = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADUlEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC")
            .expect("test PNG decodes from base64");
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let runtime = ImageGenerationRuntime::new(
            journal.clone(),
            std::sync::Arc::new(evohime_model_gateway::ModelGateway::from_provider(
                std::sync::Arc::new(TestImageProvider {
                    png: png.clone(),
                    calls: calls.clone(),
                    input_image_calls: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                }),
            )),
        )
        .with_module_registry(media_voice_registry_with_schema(
            png,
            calls.clone(),
            std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            false,
        ));
        let projection = runtime
            .start(
                "client-legacy-test",
                ImageGenerationRequest {
                    job_id: "image-job-legacy".into(),
                    idempotency_key: "image-job-legacy".into(),
                    route_id: String::new(),
                    model_id: "test-image-provider".into(),
                    allow_cloud: false,
                    operation: ImageOutputOperation::Generate,
                    prompt: "a single pixel".into(),
                    width: 1,
                    height: 1,
                    count: 1,
                    mime_type: "image/png".into(),
                    deadline_ms: None,
                    input_images: Vec::new(),
                    mask_image: None,
                },
            )
            .await
            .expect("a legacy service without spool support still completes");
        assert_eq!(projection.state, "completed");
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        drop(runtime);
        drop(journal);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn early_cancel_is_retained_and_worker_admission_is_bounded() {
        let path = std::env::temp_dir().join(format!(
            "evohime-image-generation-{}.db",
            uuid::Uuid::now_v7()
        ));
        let journal = crate::EventJournal::open(&path).expect("journal opens");
        let runtime = ImageGenerationRuntime::new(
            journal,
            std::sync::Arc::new(evohime_model_gateway::mock_gateway(Vec::new())),
        );
        runtime
            .reserve_job("image-job-1", "client-1")
            .expect("job reserved");
        assert!(!runtime
            .cancel_job("other-client", "image-job-1")
            .await
            .expect("other client cannot cancel"));
        assert!(runtime
            .cancel_job("client-1", "image-job-1")
            .await
            .expect("early cancel"));
        assert!(runtime.active.lock().expect("active lock")["image-job-1"]
            .cancellation
            .is_cancelled());
        let permits = (0..4)
            .map(|_| runtime.try_reserve_slot().expect("within capacity"))
            .collect::<Vec<_>>();
        assert!(runtime.try_reserve_slot().is_err());
        drop(permits);
        assert!(runtime.try_reserve_slot().is_ok());
        drop(runtime);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn request_hash_is_stable_and_does_not_include_raw_prompt_in_metadata() {
        let inputs = vec!["a".repeat(64)];
        let first = request_hash(ImageRequestHashInput {
            operation: ImageOutputOperation::Edit,
            prompt: "draw a blue square",
            width: 64,
            height: 64,
            count: 1,
            mime_type: "image/png",
            deadline_ms: MAX_PROVIDER_DEADLINE_MS,
            input_hashes: &inputs,
            mask_hash: None,
            workspace_hash: Some(&"c".repeat(64)),
        })
        .expect("valid image request");
        let second = request_hash(ImageRequestHashInput {
            operation: ImageOutputOperation::Edit,
            prompt: "draw a blue square",
            width: 64,
            height: 64,
            count: 1,
            mime_type: "image/png",
            deadline_ms: MAX_PROVIDER_DEADLINE_MS,
            input_hashes: &inputs,
            mask_hash: None,
            workspace_hash: Some(&"c".repeat(64)),
        })
        .expect("valid image request");
        assert_eq!(first, second);
        assert_eq!(first.len(), 64);
    }

    #[test]
    fn request_hash_enforces_operation_input_and_mask_invariants() {
        assert!(request_hash(ImageRequestHashInput {
            operation: ImageOutputOperation::Generate,
            prompt: "make an image",
            width: 32,
            height: 32,
            count: 1,
            mime_type: "image/png",
            deadline_ms: MAX_PROVIDER_DEADLINE_MS,
            input_hashes: &["a".repeat(64)],
            mask_hash: None,
            workspace_hash: None,
        })
        .is_err());
        assert!(request_hash(ImageRequestHashInput {
            operation: ImageOutputOperation::MaskEdit,
            prompt: "edit this",
            width: 32,
            height: 32,
            count: 1,
            mime_type: "image/png",
            deadline_ms: MAX_PROVIDER_DEADLINE_MS,
            input_hashes: &["a".repeat(64)],
            mask_hash: None,
            workspace_hash: None,
        })
        .is_err());
        assert!(request_hash(ImageRequestHashInput {
            operation: ImageOutputOperation::Generate,
            prompt: "make an image",
            width: 32,
            height: 32,
            count: 1,
            mime_type: "image/png",
            deadline_ms: 0,
            input_hashes: &[],
            mask_hash: None,
            workspace_hash: None,
        })
        .is_err());
    }

    #[test]
    fn unsupported_or_mismatched_mime_and_raw_bytes_fail_closed() {
        assert!(matches!(
            validate_output("image/jpeg", b"\x89PNG\r\n\x1a\n".to_vec()),
            Err(ImageValidationError::InvalidSignature)
        ));
        assert!(matches!(
            validate_output("image/webp", b"RIFF0000WEBP".to_vec()),
            Err(ImageValidationError::MimeMismatch)
        ));
        assert!(matches!(
            validate_output("image/png", vec![0; MAX_OUTPUT_BYTES + 1]),
            Err(ImageValidationError::LimitExceeded)
        ));
    }
}

/// Reference to an existing Core-owned image artifact.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ImageArtifactInput {
    /// ArtifactStore locator; no filesystem paths or remote URLs are accepted.
    pub locator: String,
    /// Caller-declared MIME, checked against decoded bytes.
    pub mime_type: String,
    /// Artifact hash domain known to an existing Core producer.
    pub artifact_kind: String,
}

/// Ephemeral Core image operation request; its prompt is never logged or persisted.
#[derive(serde::Deserialize)]
pub struct ImageGenerationRequest {
    /// Caller-generated stable job id returned immediately by authenticated IPC.
    #[serde(default)]
    pub job_id: String,
    /// Task-scoped idempotency key.
    pub idempotency_key: String,
    /// Core-selected provider route; renderer-supplied values are overwritten at the IPC boundary.
    #[serde(default)]
    pub route_id: String,
    /// Core-validated image model selected in settings.
    #[serde(default)]
    pub model_id: String,
    /// Whether this explicitly requested image call may use a cloud provider.
    #[serde(default)]
    pub allow_cloud: bool,
    /// Image generation, edit, or mask-edit operation.
    pub operation: ImageOutputOperation,
    /// User prompt retained only for this provider dispatch.
    pub prompt: String,
    /// Requested output width.
    pub width: u32,
    /// Requested output height.
    pub height: u32,
    /// Requested output count.
    pub count: u8,
    /// Requested output MIME type.
    pub mime_type: String,
    /// Optional bounded provider deadline; defaults to the Core maximum.
    #[serde(default)]
    pub deadline_ms: Option<u64>,
    /// Existing images; Generate requires none, Edit/MaskEdit require one.
    pub input_images: Vec<ImageArtifactInput>,
    /// Optional mask image; required exactly for MaskEdit.
    pub mask_image: Option<ImageArtifactInput>,
}

/// Bounded Core projection for image capability inspection.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ImageCapabilityProjection {
    /// Typed availability state.
    pub state: String,
    /// Stable reason when no compatible capability exists.
    pub reason_code: String,
    /// Non-secret adapter capability provenance.
    pub provenance: String,
    /// Core image contract version.
    pub contract_version: String,
    /// Provider capability epoch, when available.
    pub capability_epoch: u64,
    /// Supported operation names.
    pub operations: Vec<String>,
    /// Supported MIME types.
    pub mime_types: Vec<String>,
    /// Stable bounded image limits.
    pub max_bytes: u64,
    /// Stable maximum dimension.
    pub max_dimension: u32,
    /// Stable maximum decoded pixel count.
    pub max_pixels: u64,
    /// Whether this build has a native decoder for accepted output formats.
    pub decoder_available: bool,
}

impl ImageCapabilityProjection {
    /// Builds a bounded unavailable capability projection for gateway recovery states.
    pub fn unavailable(state: &str, reason_code: &str) -> Self {
        Self {
            state: state.into(),
            reason_code: reason_code.into(),
            provenance: String::new(),
            contract_version: CONTRACT_VERSION.into(),
            capability_epoch: 0,
            operations: Vec::new(),
            mime_types: Vec::new(),
            max_bytes: MAX_OUTPUT_BYTES as u64,
            max_dimension: MAX_DIMENSION,
            max_pixels: MAX_PIXELS,
            decoder_available: cfg!(windows),
        }
    }
}

/// Result of a Core image operation, containing metadata and ArtifactStore references only.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ImageJobProjection {
    /// Core-generated job identifier.
    pub job_id: String,
    /// Durable lifecycle state.
    pub state: String,
    /// Current optimistic revision.
    pub revision: u64,
    /// Request content digest; prompt text is never returned.
    pub request_hash: String,
    /// Safe metadata snapshot.
    pub snapshot_json: Vec<u8>,
    /// Artifact references and verified dimensions, when complete.
    pub result_json: Option<serde_json::Value>,
    /// Stable reason code only.
    pub error_code: Option<String>,
}

/// Errors from image-generation orchestration.
#[derive(Debug, thiserror::Error)]
pub enum ImageGenerationError {
    /// Request bounds or artifact references are invalid.
    #[error("invalid image request: {0}")]
    InvalidRequest(&'static str),
    /// No provider route implements the requested image operation.
    #[error("image generation unsupported: {0}")]
    Unsupported(&'static str),
    /// Durable metadata could not be read or written.
    #[error("image job persistence failed")]
    Persistence,
    /// Provider request ended with an ambiguous remote outcome.
    #[error("image provider outcome unknown")]
    UnknownOutcome,
    /// Validated output could not be published.
    #[error("image artifact publication failed")]
    ArtifactPublication,
}

/// Core-owned image job runtime using ModelGateway and existing local owners.
pub struct ImageGenerationRuntime {
    journal: crate::EventJournal,
    gateway: std::sync::Arc<evohime_model_gateway::ModelGateway>,
    gateway_slot: Option<crate::core_agent::SharedModelGateway>,
    route_id: String,
    active: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, ActiveImageJob>>>,
    verified_artifacts: std::sync::Arc<std::sync::Mutex<std::collections::HashSet<(String, u64)>>>,
    artifact_read_cache: std::sync::Arc<
        std::sync::Mutex<std::collections::HashMap<ImageArtifactCacheKey, CachedImageArtifact>>,
    >,
    slots: std::sync::Arc<tokio::sync::Semaphore>,
    module_registry: Option<crate::module_registry::ModuleRegistry>,
    spool_root: std::path::PathBuf,
}

impl ImageGenerationRuntime {
    /// Reconciles durable image jobs independently of provider configuration.
    pub async fn recover_durable_jobs(
        journal: &crate::EventJournal,
    ) -> Result<usize, ImageGenerationError> {
        let database = journal.database().lock().await;
        evohime_local_storage::domains::image_generation::ImageGenerationStore::new(
            database.connection(),
        )
        .recover_after_restart(image_now_ms())
        .map_err(|_| ImageGenerationError::Persistence)
    }

    /// Creates an image runtime for the gateway's Core-selected default route.
    pub fn new(
        journal: crate::EventJournal,
        gateway: std::sync::Arc<evohime_model_gateway::ModelGateway>,
    ) -> Self {
        Self {
            journal,
            route_id: gateway.default_route_id().to_owned(),
            gateway,
            gateway_slot: None,
            active: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            verified_artifacts: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashSet::new(),
            )),
            artifact_read_cache: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
            slots: std::sync::Arc::new(tokio::sync::Semaphore::new(4)),
            module_registry: None,
            spool_root: crate::paths::get_data_directory()
                .join("runtime")
                .join("media-spool"),
        }
    }

    /// Uses the process-wide gateway slot so new image jobs observe live provider updates.
    pub fn with_shared_gateway(mut self, slot: crate::core_agent::SharedModelGateway) -> Self {
        self.gateway_slot = Some(slot);
        self
    }

    fn gateway_snapshot(&self) -> std::sync::Arc<evohime_model_gateway::ModelGateway> {
        self.gateway_slot
            .as_ref()
            .and_then(|slot| {
                slot.read()
                    .ok()
                    .map(|gateway| std::sync::Arc::clone(&*gateway))
            })
            .unwrap_or_else(|| std::sync::Arc::clone(&self.gateway))
    }

    /// Переопределяет корень каталогов обмена (тесты и диагностика).
    pub fn with_spool_root(mut self, spool_root: impl Into<std::path::PathBuf>) -> Self {
        self.spool_root = spool_root.into();
        self
    }

    /// Создаёт пустой каталог обмена внутри корня рантайма.
    fn new_spool(&self) -> Result<MediaSpool, ImageValidationError> {
        MediaSpool::create(&self.spool_root)
    }

    /// Attaches the runtime [`crate::module_registry::ModuleRegistry`] used to
    /// delegate image decoding and validation to `evohime-media-voice`.
    pub fn with_module_registry(
        mut self,
        module_registry: crate::module_registry::ModuleRegistry,
    ) -> Self {
        self.module_registry = Some(module_registry);
        self
    }

    /// Сообщает, объявил ли модуль `media-voice` спул-обмен в схеме
    /// возможности. Это и есть согласование протокола: модули обновляются
    /// независимо, и новый Core обязан уметь работать со старым сервисом.
    fn service_supports_spool(&self, capability: &str) -> bool {
        let Some(registry) = &self.module_registry else {
            return false;
        };
        registry
            .capability(capability)
            .and_then(|descriptor| {
                descriptor
                    .input_schema
                    .get("properties")
                    .and_then(|properties| {
                        properties.get(evohime_service_contract::spool::SPOOL_DIR_PROPERTY)
                    })
                    .map(|_| ())
            })
            .is_some()
    }

    async fn validate_image_via_service(
        &self,
        declared_mime: &str,
        bytes: Vec<u8>,
    ) -> Result<ValidatedImage, ImageValidationError> {
        let mime = validate_header(declared_mime, &bytes)?;
        let Some(registry) = &self.module_registry else {
            return Err(ImageValidationError::DecoderUnavailable);
        };
        let spool = self.new_spool()?;
        let spool_supported = self.service_supports_spool("media.validate_image");
        let payload = if spool_supported {
            let blob = spool.write(&bytes)?;
            // Путь обязан быть UTF-8: JSON-кадр не может нести байты пути, а
            // молчаливая потеря символов увела бы сервис в чужой каталог.
            let spool_dir = spool
                .path()
                .to_str()
                .ok_or(ImageValidationError::DecoderUnavailable)?;
            serde_json::json!({
                "declared_mime": declared_mime,
                "spool_dir": spool_dir,
                "blob": blob,
            })
        } else {
            // Старый сервис без спула: встроенный base64 в пределах кадра.
            use base64::Engine;
            serde_json::json!({
                "declared_mime": declared_mime,
                "bytes_base64": base64::engine::general_purpose::STANDARD.encode(&bytes),
            })
        };
        let response = registry
            .invoke_if_ready(
                format!("media-validate-{}", crate::sha256_hex(&bytes)),
                "media.validate_image",
                payload,
                None,
                |_| Ok(()),
            )
            .await
            .ok_or(ImageValidationError::DecoderUnavailable)?
            .map_err(|_| ImageValidationError::DecodeFailed)?;
        let width = response
            .get("width")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok())
            .ok_or(ImageValidationError::DecodeFailed)?;
        let height = response
            .get("height")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok())
            .ok_or(ImageValidationError::DecodeFailed)?;
        if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(ImageValidationError::DimensionsExceeded);
        }
        Ok(ValidatedImage {
            mime_type: mime,
            width,
            height,
            sha256: hex::encode(Sha256::digest(&bytes)),
            bytes,
        })
    }

    /// Returns capability metadata without exposing provider endpoints or credentials.
    pub fn capability(&self) -> ImageCapabilityProjection {
        let capability = match self
            .gateway
            .image_output_capability_for_route(&self.route_id)
        {
            Ok(Some(capability)) => capability,
            Ok(None) => {
                return ImageCapabilityProjection::unavailable(
                    "unsupported",
                    "no_image_output_adapter",
                );
            }
            Err(evohime_model_gateway::providers::ProviderError::Config(reason))
                if reason == "invalid_image_output_capability" =>
            {
                return ImageCapabilityProjection::unavailable(
                    "stale",
                    "invalid_image_output_capability",
                );
            }
            Err(_) => {
                return ImageCapabilityProjection::unavailable("unknown", "route_unavailable");
            }
        };
        let operations = capability
            .operations
            .iter()
            .map(|operation| match operation {
                ImageOutputOperation::Generate => "generate",
                ImageOutputOperation::Edit => "edit",
                ImageOutputOperation::MaskEdit => "mask_edit",
            })
            .map(str::to_owned)
            .collect();
        ImageCapabilityProjection {
            state: "supported".into(),
            reason_code: String::new(),
            provenance: capability.provenance,
            contract_version: CONTRACT_VERSION.into(),
            capability_epoch: capability.capability_epoch,
            operations,
            mime_types: capability.mime_types,
            max_bytes: capability.max_bytes.min(MAX_TOTAL_OUTPUT_BYTES as u64),
            max_dimension: capability
                .max_width
                .min(capability.max_height)
                .min(MAX_DIMENSION),
            max_pixels: capability.max_pixels.min(MAX_PIXELS),
            decoder_available: cfg!(windows),
        }
    }

    /// Rejects requests that cannot be admitted before IPC reports them accepted.
    pub async fn preflight_request(
        &self,
        request: &ImageGenerationRequest,
    ) -> Result<(), ImageGenerationError> {
        if !cfg!(windows) {
            return Err(ImageGenerationError::Unsupported(
                "image_decoder_unavailable",
            ));
        }
        let gateway = self.gateway_snapshot();
        let route_id = if request.route_id.trim().is_empty() {
            self.route_id.as_str()
        } else {
            request.route_id.as_str()
        };
        let model_id = if request.model_id.trim().is_empty() {
            gateway
                .route_model_name(route_id)
                .map_err(|_| ImageGenerationError::Unsupported("route_unavailable"))?
        } else {
            request.model_id.as_str()
        };
        let capability = gateway
            .image_output_capability_for_model(route_id, model_id)
            .await
            .map_err(|_| ImageGenerationError::Unsupported("route_unavailable"))?
            .ok_or(ImageGenerationError::Unsupported("no_image_output_adapter"))?;
        if !capability.operations.contains(&request.operation)
            || !capability.mime_types.contains(&request.mime_type)
            || (request.width == 0) != (request.height == 0)
            || request.width > capability.max_width.min(MAX_DIMENSION)
            || request.height > capability.max_height.min(MAX_DIMENSION)
            || (request.width > 0
                && u64::from(request.width).saturating_mul(u64::from(request.height))
                    > capability.max_pixels.min(MAX_PIXELS))
            || request.count == 0
            || request.count > capability.max_outputs.min(MAX_OUTPUT_COUNT)
        {
            return Err(ImageGenerationError::Unsupported(
                "operation_or_bounds_unavailable",
            ));
        }
        let provider_request = evohime_model_gateway::ImageProviderRequest {
            model: model_id.to_owned(),
            operation: request.operation,
            prompt: String::new(),
            width: request.width,
            height: request.height,
            count: request.count,
            mime_type: request.mime_type.clone(),
            required_privacy: evohime_model_gateway::PrivacyClass::Restricted,
            allow_cloud: request.allow_cloud,
            input_images: Vec::new(),
            mask_image: None,
        };
        gateway
            .preflight_image_output_for_model(
                route_id,
                Some(capability.capability_epoch),
                &provider_request,
            )
            .await
            .map_err(|_| ImageGenerationError::Unsupported("image_route_preflight_rejected"))?;
        if request.idempotency_key != request.job_id
            || request.job_id.is_empty()
            || request.job_id.len() > 128
            || !request
                .job_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return Err(ImageGenerationError::InvalidRequest("job_id_invalid"));
        }
        if request
            .deadline_ms
            .is_some_and(|deadline| !(1..=MAX_PROVIDER_DEADLINE_MS).contains(&deadline))
        {
            return Err(ImageGenerationError::InvalidRequest("deadline_limit"));
        }
        collect_input_specs(request)?;
        Ok(())
    }

    /// Reconciles interrupted image jobs before accepting IPC requests.
    pub async fn recover_after_restart(&self) -> Result<usize, ImageGenerationError> {
        Self::recover_durable_jobs(&self.journal).await
    }

    /// Returns an image job only to the authenticated client that created it.
    pub async fn get_job(
        &self,
        client_id: &str,
        job_id: &str,
    ) -> Result<Option<ImageJobProjection>, ImageGenerationError> {
        let database = self.journal.database().lock().await;
        let mut record =
            evohime_local_storage::domains::image_generation::ImageGenerationStore::new(
                database.connection(),
            )
            .get(job_id)
            .map_err(|_| ImageGenerationError::Persistence)?;
        let Some(mut record) = record.take().filter(|record| record.task_id == client_id) else {
            return Ok(None);
        };
        if record.state == evohime_local_storage::image_generation_store::ImageJobState::Completed {
            let cache_key = (job_id.to_owned(), record.revision);
            let already_verified = self
                .verified_artifacts
                .lock()
                .map_err(|_| ImageGenerationError::Persistence)?
                .contains(&cache_key);
            if !already_verified {
                let store = evohime_local_storage::domains::workflow::ArtifactStore::new(
                    database.connection(),
                );
                if verify_published_artifacts(&store, client_id, record.result_json.as_deref()) {
                    let mut verified = self
                        .verified_artifacts
                        .lock()
                        .map_err(|_| ImageGenerationError::Persistence)?;
                    if verified.len() >= 256 {
                        verified.clear();
                    }
                    verified.insert(cache_key);
                } else {
                    let transitioned = evohime_local_storage::domains::image_generation::ImageGenerationStore::new(
                        database.connection(),
                    )
                    .transition(
                        job_id,
                        record.revision,
                        evohime_local_storage::image_generation_store::ImageJobState::Failed,
                        &record.snapshot_json,
                        None,
                        Some("published_artifact_integrity_failed"),
                        image_now_ms(),
                    )
                    .map_err(|_| ImageGenerationError::Persistence)?;
                    if transitioned {
                        record.state =
                            evohime_local_storage::image_generation_store::ImageJobState::Failed;
                        record.revision = record.revision.saturating_add(1);
                        record.result_json = None;
                        record.error_code = Some("published_artifact_integrity_failed".into());
                    } else {
                        return Err(ImageGenerationError::Persistence);
                    }
                }
            }
        }
        Ok(Some(project_record(record)))
    }

    /// Reads one bounded artifact chunk only for the task that owns a completed image job.
    pub async fn read_artifact_chunk(
        &self,
        owner_task_id: &str,
        job_id: &str,
        artifact_index: usize,
        offset: u64,
    ) -> Result<Option<serde_json::Value>, ImageGenerationError> {
        let Some(job) = self.get_job(owner_task_id, job_id).await? else {
            return Ok(None);
        };
        if job.state != "completed" {
            return Ok(Some(serde_json::json!({
                "status": "not_ready",
                "job_id": job_id,
                "artifact_index": artifact_index
            })));
        }
        let artifacts = job
            .result_json
            .as_ref()
            .and_then(|result| result.get("artifacts"))
            .and_then(serde_json::Value::as_array)
            .filter(|artifacts| {
                !artifacts.is_empty() && artifacts.len() <= MAX_OUTPUT_COUNT as usize
            })
            .ok_or(ImageGenerationError::InvalidRequest(
                "image_artifact_missing",
            ))?;
        let artifact =
            artifacts
                .get(artifact_index)
                .ok_or(ImageGenerationError::InvalidRequest(
                    "image_artifact_index_invalid",
                ))?;
        let locator = artifact
            .get("locator")
            .and_then(serde_json::Value::as_str)
            .filter(|locator| locator.starts_with("artifact://") && locator.len() <= 512)
            .ok_or(ImageGenerationError::InvalidRequest(
                "image_artifact_locator_invalid",
            ))?;
        let mime_type = artifact
            .get("mime_type")
            .and_then(serde_json::Value::as_str)
            .filter(|mime| ImageMimeType::parse(mime).is_some())
            .ok_or(ImageGenerationError::InvalidRequest(
                "image_artifact_mime_invalid",
            ))?;
        let width = artifact
            .get("width")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let height = artifact
            .get("height")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let cache_key = (
            owner_task_id.to_owned(),
            job_id.to_owned(),
            job.revision,
            artifact_index,
        );
        let now = std::time::Instant::now();
        let cached = {
            let mut cache = self
                .artifact_read_cache
                .lock()
                .map_err(|_| ImageGenerationError::Persistence)?;
            cache.retain(|_, entry| {
                now.duration_since(entry.accessed_at) <= ARTIFACT_READ_CACHE_TTL
            });
            cache.get_mut(&cache_key).map(|entry| {
                entry.accessed_at = now;
                std::sync::Arc::clone(&entry.bytes)
            })
        };
        let bytes = if let Some(bytes) = cached {
            bytes
        } else {
            let bytes = {
                let database = self.journal.database().lock().await;
                let store = evohime_local_storage::domains::workflow::ArtifactStore::new(
                    database.connection(),
                );
                store
                    .read_bytes_bounded(
                        locator,
                        owner_task_id,
                        &[],
                        ARTIFACT_KIND,
                        image_now_ms(),
                        MAX_OUTPUT_BYTES as u64,
                    )
                    .map_err(|_| {
                        ImageGenerationError::InvalidRequest("image_artifact_unreadable")
                    })?
            };
            let bytes = std::sync::Arc::new(bytes);
            if bytes.len() <= MAX_ARTIFACT_READ_CACHE_BYTES {
                let mut cache = self
                    .artifact_read_cache
                    .lock()
                    .map_err(|_| ImageGenerationError::Persistence)?;
                let mut cached_bytes = cache.values().map(|entry| entry.bytes.len()).sum::<usize>();
                while cached_bytes.saturating_add(bytes.len()) > MAX_ARTIFACT_READ_CACHE_BYTES
                    || cache.len() >= 16
                {
                    let oldest = cache
                        .iter()
                        .min_by_key(|(_, entry)| entry.accessed_at)
                        .map(|(key, _)| key.clone());
                    let Some(oldest) = oldest else { break };
                    if let Some(removed) = cache.remove(&oldest) {
                        cached_bytes = cached_bytes.saturating_sub(removed.bytes.len());
                    }
                }
                cache.insert(
                    cache_key.clone(),
                    CachedImageArtifact {
                        bytes: std::sync::Arc::clone(&bytes),
                        accessed_at: now,
                    },
                );
            }
            bytes
        };
        let offset = usize::try_from(offset)
            .map_err(|_| ImageGenerationError::InvalidRequest("image_artifact_offset_invalid"))?;
        if offset > bytes.len() {
            return Err(ImageGenerationError::InvalidRequest(
                "image_artifact_offset_invalid",
            ));
        }
        let end = offset
            .saturating_add(ARTIFACT_READ_CHUNK_BYTES)
            .min(bytes.len());
        use base64::Engine;
        let result = serde_json::json!({
            "status": "chunk",
            "job_id": job_id,
            "task_id": owner_task_id,
            "artifact_index": artifact_index,
            "mime_type": mime_type,
            "width": width,
            "height": height,
            "offset": offset,
            "total_bytes": bytes.len(),
            "next_offset": end,
            "complete": end == bytes.len(),
            "chunk_base64": base64::engine::general_purpose::STANDARD.encode(&bytes[offset..end])
        });
        if end == bytes.len() {
            if let Ok(mut cache) = self.artifact_read_cache.lock() {
                cache.remove(&cache_key);
            }
        }
        Ok(Some(result))
    }

    /// Cancels a job only before its provider dispatch marker is durable.
    pub async fn cancel_job(
        &self,
        client_id: &str,
        job_id: &str,
    ) -> Result<bool, ImageGenerationError> {
        let record = {
            let database = self.journal.database().lock().await;
            evohime_local_storage::domains::image_generation::ImageGenerationStore::new(
                database.connection(),
            )
            .get(job_id)
            .map_err(|_| ImageGenerationError::Persistence)?
        };
        let Some(record) = record else {
            if let Ok(active) = self.active.lock() {
                if let Some(job) = active.get(job_id).filter(|job| job.client_id == client_id) {
                    job.cancellation.cancel();
                    return Ok(true);
                }
            }
            return Ok(false);
        };
        if record.task_id != client_id {
            return Ok(false);
        }
        if !matches!(
            record.state,
            evohime_local_storage::image_generation_store::ImageJobState::Preflight
                | evohime_local_storage::image_generation_store::ImageJobState::Queued
        ) {
            return Ok(false);
        }
        if !transition_job(
            &self.journal,
            job_id,
            record.revision,
            evohime_local_storage::image_generation_store::ImageJobState::Cancelled,
            &record.snapshot_json,
            None,
            Some("cancelled_before_dispatch"),
            image_now_ms(),
        )
        .await?
        {
            return Ok(false);
        }
        if let Ok(active) = self.active.lock() {
            if let Some(job) = active.get(job_id).filter(|job| job.client_id == client_id) {
                job.cancellation.cancel();
            }
        }
        Ok(true)
    }

    async fn load_input_artifacts(
        &self,
        client_id: &str,
        inputs: &[&ImageArtifactInput],
        mask: Option<&ImageArtifactInput>,
    ) -> Result<Vec<(String, Vec<u8>)>, ImageGenerationError> {
        let mut ordered = inputs.to_vec();
        if let Some(mask) = mask {
            ordered.push(mask);
        }
        let mut decoded_inputs = Vec::with_capacity(ordered.len());
        let mut total_input_bytes = 0usize;
        for input in ordered {
            let expected_hash = artifact_locator_hash(&input.locator)?;
            if input.locator.len() > 512
                || !matches!(
                    input.artifact_kind.as_str(),
                    "generated_image" | "image_input" | "browser_screenshot"
                )
            {
                return Err(ImageGenerationError::InvalidRequest(
                    "input_artifact_ref_invalid",
                ));
            }
            let encoded = {
                let database = self.journal.database().lock().await;
                let store = evohime_local_storage::domains::workflow::ArtifactStore::new(
                    database.connection(),
                );
                let reference = store
                    .get_ref(&input.locator)
                    .map_err(|_| ImageGenerationError::Persistence)?
                    .ok_or(ImageGenerationError::InvalidRequest(
                        "input_artifact_missing",
                    ))?;
                if reference.task_id != client_id
                    || reference.privacy != evohime_context_budget::item::Privacy::Workspace
                    || reference.content_hash != expected_hash
                {
                    return Err(ImageGenerationError::InvalidRequest(
                        "input_artifact_owner_or_hash",
                    ));
                }
                store
                    .read_bytes_bounded(
                        &input.locator,
                        client_id,
                        &[],
                        &input.artifact_kind,
                        image_now_ms(),
                        MAX_OUTPUT_BYTES as u64,
                    )
                    .map_err(|_| {
                        ImageGenerationError::InvalidRequest("input_artifact_unreadable")
                    })?
            };
            total_input_bytes = total_input_bytes.saturating_add(encoded.len());
            if total_input_bytes > MAX_INPUT_BYTES {
                return Err(ImageGenerationError::InvalidRequest("input_bytes_limit"));
            }
            let mime = input.mime_type.clone();
            let image = self
                .validate_image_via_service(&mime, encoded)
                .await
                .map_err(|_| ImageGenerationError::InvalidRequest("input_decode_failed"))?;
            decoded_inputs.push((mime, image.bytes));
        }
        Ok(decoded_inputs)
    }

    /// Делегирует исполнение одной допущенной заявки внешнему
    /// `evohime-media-voice` (план 203.1): провайдерский вызов и валидация
    /// вывода выполняются в сервисе, ядро владеет только durable-состоянием
    /// заявки и публикацией артефактов.
    ///
    /// Байты изображений идут через [`MediaSpool`], а не внутри кадра: кадр
    /// сервисного контракта ограничен `1 МиБ`, одно изображение — `8 МиБ`.
    /// Старый сервис без спула (модули обновляются независимо) принимает
    /// base64 внутри кадра; такой обмен остаётся ограничен размером кадра.
    async fn generate_via_service(
        &self,
        route_id: &str,
        model_id: &str,
        allow_cloud: bool,
        request: &ImageGenerationRequest,
        capability_epoch: u64,
        inputs: &[(String, Vec<u8>)],
        mask_index: Option<usize>,
    ) -> Result<Vec<ServiceValidatedOutput>, ImageGenerationError> {
        let spool_supported = self.service_supports_spool("media.generate_image");
        // Старый сервис принимает байты только внутри кадра. Отправлять ему
        // base64 заведомо больше лимита — гарантированный сбой транспорта,
        // поэтому причина называется честно, а не как неизвестный исход.
        if !spool_supported {
            let encoded_bytes: usize = inputs.iter().map(|(_, bytes)| bytes.len()).sum();
            if encoded_bytes.saturating_mul(4) / 3 + 64 > MAX_SERVICE_FRAME_BYTES_FOR_LEGACY {
                return Err(ImageGenerationError::Unsupported(
                    "media_service_spool_unavailable",
                ));
            }
        }
        // Каталог обмена нужен только при спул-протоколе: старый сервис берёт
        // байты из кадра, и создавать для него каталог было бы мусором.
        let spool = if spool_supported {
            Some(
                self.new_spool()
                    .map_err(|_| ImageGenerationError::InvalidRequest("media_spool_unavailable"))?,
            )
        } else {
            None
        };
        let write_input =
            |mime: &String, bytes: &Vec<u8>| -> Result<serde_json::Value, ImageGenerationError> {
                if let Some(spool) = spool.as_ref() {
                    let blob = spool.write(bytes).map_err(|_| {
                        ImageGenerationError::InvalidRequest("media_spool_unavailable")
                    })?;
                    return Ok(serde_json::json!({ "mime_type": mime, "blob": blob }));
                }
                use base64::Engine;
                Ok(serde_json::json!({
                    "mime_type": mime,
                    "bytes_base64": base64::engine::general_purpose::STANDARD.encode(bytes),
                }))
            };
        let input_images = inputs[..mask_index.unwrap_or(inputs.len())]
            .iter()
            .map(|(mime, bytes)| write_input(mime, bytes))
            .collect::<Result<Vec<_>, _>>()?;
        let mask_image = mask_index
            .and_then(|index| inputs.get(index))
            .map(|(mime, bytes)| write_input(mime, bytes))
            .transpose()?;
        let mut payload = serde_json::json!({
            "route": route_id,
            "model": model_id,
            "operation": request.operation,
            "prompt": request.prompt,
            "width": request.width,
            "height": request.height,
            "count": request.count,
            "mime_type": request.mime_type,
            "deadline_ms": request.deadline_ms.unwrap_or(MAX_PROVIDER_DEADLINE_MS),
            "capability_epoch": capability_epoch,
            "allow_cloud": allow_cloud,
            "input_images": input_images,
            "mask_image": mask_image,
        });
        if let Some(spool) = spool.as_ref() {
            let spool_dir = spool
                .path()
                .to_str()
                .ok_or(ImageGenerationError::InvalidRequest(
                    "media_spool_unavailable",
                ))?;
            payload["spool_dir"] = serde_json::Value::String(spool_dir.to_owned());
        }
        let request_id = format!(
            "media-generate-{}",
            crate::sha256_hex(payload.to_string().as_bytes())
        );
        let outcome =
            match &self.module_registry {
                Some(registry) => {
                    registry
                        .invoke_if_ready(request_id, "media.generate_image", payload, None, |_| {
                            Ok(())
                        })
                        .await
                }
                // Реестр сервисов не подключён: исполнение недоступно, как и при
                // остановленном сервисе.
                None => None,
            };
        let response = match outcome {
            Some(Ok(value)) => value,
            Some(Err(error)) if error.message == "image_capability_or_route_stale" => {
                return Err(ImageGenerationError::Unsupported(
                    "image_capability_or_route_stale",
                ));
            }
            // Ошибки валидации вывода сервис возвращает кодом причины;
            // неизвестные причины маскируются под недоступность провайдера.
            Some(Err(error)) => {
                let reason: &'static str = match error.message.as_str() {
                    "provider_output_decode_failed" => "provider_output_decode_failed",
                    "provider_output_bytes_limit" => "provider_output_bytes_limit",
                    "provider_output_count_mismatch" => "provider_output_count_mismatch",
                    "provider_output_validation_failed" => "provider_output_validation_failed",
                    // Каталог обмена недоступен — локальная ошибка исполнения,
                    // а не неопределённый исход провайдера.
                    "media_spool_unavailable" => "media_spool_unavailable",
                    _ => return Err(ImageGenerationError::UnknownOutcome),
                };
                return Err(ImageGenerationError::InvalidRequest(reason));
            }
            // Сервис не зарегистрирован, не готов, время вышло или ответил
            // неожиданно — исход неизвестен.
            None => {
                return Err(ImageGenerationError::UnknownOutcome);
            }
        };
        let outputs = response
            .get("outputs")
            .and_then(serde_json::Value::as_array)
            .ok_or(ImageGenerationError::UnknownOutcome)?;
        if outputs.len() > MAX_SPOOL_BLOBS {
            return Err(ImageGenerationError::InvalidRequest(
                "provider_output_count_mismatch",
            ));
        }
        let mut validated = Vec::with_capacity(outputs.len());
        for output in outputs {
            let mime_type = output
                .get("mime_type")
                .and_then(serde_json::Value::as_str)
                .ok_or(ImageGenerationError::UnknownOutcome)?;
            let width = output
                .get("width")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .ok_or(ImageGenerationError::UnknownOutcome)?;
            let height = output
                .get("height")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .ok_or(ImageGenerationError::UnknownOutcome)?;
            let bytes = match output.get("blob") {
                Some(value) => {
                    let reference: SpoolBlobRef = serde_json::from_value(value.clone())
                        .map_err(|_| ImageGenerationError::UnknownOutcome)?;
                    let spool = spool.as_ref().ok_or(ImageGenerationError::UnknownOutcome)?;
                    spool.read(&reference).map_err(|_| {
                        ImageGenerationError::InvalidRequest("provider_output_decode_failed")
                    })?
                }
                // Старый сервис без спула возвращает байты прямо в кадре.
                None => {
                    use base64::Engine;
                    let encoded = output
                        .get("bytes_base64")
                        .and_then(serde_json::Value::as_str)
                        .ok_or(ImageGenerationError::UnknownOutcome)?;
                    base64::engine::general_purpose::STANDARD
                        .decode(encoded)
                        .map_err(|_| {
                            ImageGenerationError::InvalidRequest("provider_output_decode_failed")
                        })?
                }
            };
            validated.push(ServiceValidatedOutput {
                mime_type: mime_type.to_owned(),
                width,
                height,
                bytes,
            });
        }
        Ok(validated)
    }

    /// Runs one validated generation/edit request and persists only bounded metadata.
    pub async fn start(
        &self,
        client_id: &str,
        request: ImageGenerationRequest,
    ) -> Result<ImageJobProjection, ImageGenerationError> {
        let permit = self
            .slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| ImageGenerationError::Persistence)?;
        self.start_with_permit(client_id, request, permit).await
    }

    /// Reserves one bounded worker slot without queueing unbounded detached jobs.
    pub fn try_reserve_slot(
        &self,
    ) -> Result<tokio::sync::OwnedSemaphorePermit, ImageGenerationError> {
        self.slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| ImageGenerationError::Unsupported("image_job_capacity_reached"))
    }

    /// Reserves an early cancellation token for a job before its durable row exists.
    pub fn reserve_job(&self, job_id: &str, client_id: &str) -> Result<(), ImageGenerationError> {
        if job_id.is_empty()
            || job_id.len() > 128
            || client_id.is_empty()
            || client_id.len() > 128
            || !job_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return Err(ImageGenerationError::InvalidRequest("job_id_invalid"));
        }
        let mut active = self
            .active
            .lock()
            .map_err(|_| ImageGenerationError::Persistence)?;
        if let Some(existing) = active.get(job_id) {
            return if existing.client_id == client_id {
                Err(ImageGenerationError::InvalidRequest("job_already_active"))
            } else {
                Err(ImageGenerationError::InvalidRequest(
                    "job_id_owned_by_other_client",
                ))
            };
        }
        active.insert(
            job_id.to_owned(),
            ActiveImageJob {
                client_id: client_id.to_owned(),
                cancellation: tokio_util::sync::CancellationToken::new(),
            },
        );
        Ok(())
    }

    /// Executes a previously admitted image request while holding its bounded slot.
    pub async fn start_with_permit(
        &self,
        client_id: &str,
        request: ImageGenerationRequest,
        permit: tokio::sync::OwnedSemaphorePermit,
    ) -> Result<ImageJobProjection, ImageGenerationError> {
        let job_id = request.job_id.clone();
        if job_id.is_empty()
            || job_id.len() > 128
            || request.idempotency_key != job_id
            || !job_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return Err(ImageGenerationError::InvalidRequest("job_id_invalid"));
        }
        let token = {
            let mut active = self
                .active
                .lock()
                .map_err(|_| ImageGenerationError::Persistence)?;
            if active
                .get(&job_id)
                .is_some_and(|job| job.client_id != client_id)
            {
                return Err(ImageGenerationError::InvalidRequest(
                    "job_id_owned_by_other_client",
                ));
            }
            active
                .entry(job_id.clone())
                .or_insert_with(|| ActiveImageJob {
                    client_id: client_id.to_owned(),
                    cancellation: tokio_util::sync::CancellationToken::new(),
                })
                .cancellation
                .clone()
        };
        let _active_guard = ActiveImageJobGuard {
            active: self.active.clone(),
            job_id: job_id.clone(),
        };
        let gateway = self.gateway_snapshot();
        let route_id = if request.route_id.trim().is_empty() {
            self.route_id.clone()
        } else {
            request.route_id.clone()
        };
        let model_id = if request.model_id.trim().is_empty() {
            gateway
                .route_model_name(&route_id)
                .map_err(|_| ImageGenerationError::Unsupported("route_unavailable"))?
                .to_owned()
        } else {
            request.model_id.clone()
        };
        let capability = gateway
            .image_output_capability_for_model(&route_id, &model_id)
            .await
            .map_err(|_| ImageGenerationError::Unsupported("route_unavailable"))?
            .ok_or(ImageGenerationError::Unsupported("no_image_output_adapter"))?;
        if !capability.operations.contains(&request.operation)
            || !capability.mime_types.contains(&request.mime_type)
            || (request.width == 0) != (request.height == 0)
            || request.width > capability.max_width
            || request.height > capability.max_height
            || (request.width > 0
                && u64::from(request.width).saturating_mul(u64::from(request.height))
                    > capability.max_pixels)
            || request.count > capability.max_outputs
        {
            return Err(ImageGenerationError::Unsupported(
                "operation_or_bounds_unavailable",
            ));
        }
        if !cfg!(windows) {
            return Err(ImageGenerationError::Unsupported(
                "image_decoder_unavailable",
            ));
        }
        if client_id.is_empty() || client_id.len() > 128 {
            return Err(ImageGenerationError::InvalidRequest("client_id_limit"));
        }
        let input_specs = collect_input_specs(&request)?;
        let mut input_hashes = input_specs
            .iter()
            .map(|input| artifact_locator_hash(&input.locator))
            .collect::<Result<Vec<_>, _>>()?;
        let mask_index = request.mask_image.as_ref().map(|_| input_hashes.len());
        if let Some(mask) = request.mask_image.as_ref() {
            input_hashes.push(artifact_locator_hash(&mask.locator)?);
        }
        let mask_hash = mask_index.map(|index| input_hashes[index].as_str());
        let request_hash = request_hash(ImageRequestHashInput {
            operation: request.operation,
            prompt: &request.prompt,
            width: request.width,
            height: request.height,
            count: request.count,
            mime_type: &request.mime_type,
            deadline_ms: request.deadline_ms.unwrap_or(MAX_PROVIDER_DEADLINE_MS),
            input_hashes: &input_hashes[..mask_index.unwrap_or(input_hashes.len())],
            mask_hash,
            workspace_hash: None,
        })
        .map_err(|_| ImageGenerationError::InvalidRequest("request_bounds"))?;
        let request_hash =
            crate::sha256_hex(format!("{route_id}\0{model_id}\0{request_hash}").as_bytes());
        let now_ms = image_now_ms();
        let snapshot_json = serde_json::to_vec(&serde_json::json!({
            "contract_version": CONTRACT_VERSION,
            "operation": request.operation,
            "request_hash": request_hash,
            "route_id": route_id,
            "model_id": model_id,
            "capability_epoch": capability.capability_epoch,
            "capability_snapshot": {
                "provenance": capability.provenance,
                "operations": capability.operations,
                "mime_types": capability.mime_types,
                "max_bytes": capability.max_bytes.min(MAX_TOTAL_OUTPUT_BYTES as u64),
                "max_width": capability.max_width.min(MAX_DIMENSION),
                "max_height": capability.max_height.min(MAX_DIMENSION),
                "max_pixels": capability.max_pixels.min(MAX_PIXELS),
                "max_outputs": capability.max_outputs.min(MAX_OUTPUT_COUNT),
                "privacy_boundary": capability.privacy_boundary,
                "execution_class": capability.execution_class,
            },
            "policy_hash": hex::encode(Sha256::digest(format!("core-image-policy/v1|restricted|cloud={}|artifact-export=explicit", request.allow_cloud).as_bytes())),
            "width": request.width,
            "height": request.height,
            "count": request.count,
            "mime_type": request.mime_type,
            "deadline_ms": request.deadline_ms.unwrap_or(MAX_PROVIDER_DEADLINE_MS),
            "input_hashes": input_hashes,
            "allow_cloud": request.allow_cloud,
            "privacy": "restricted"
        }))
        .map_err(|_| ImageGenerationError::Persistence)?;
        let record = evohime_local_storage::image_generation_store::ImageJobRecord {
            job_id: job_id.clone(),
            task_id: client_id.into(),
            idempotency_key: request.idempotency_key.clone(),
            request_hash: request_hash.clone(),
            state: evohime_local_storage::image_generation_store::ImageJobState::Preflight,
            revision: 1,
            snapshot_json,
            result_json: None,
            error_code: None,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        };
        let inserted = {
            let database = self.journal.database().lock().await;
            evohime_local_storage::domains::image_generation::ImageGenerationStore::new(
                database.connection(),
            )
            .insert_preflight(&record)
            .map_err(|_| ImageGenerationError::Persistence)?
        };
        let record = match inserted {
            evohime_local_storage::image_generation_store::InsertImageJobOutcome::Created(
                record,
            ) => record,
            evohime_local_storage::image_generation_store::InsertImageJobOutcome::Existing(
                record,
            ) => {
                drop(permit);
                return Ok(project_record(record));
            }
        };
        if !transition_job(
            &self.journal,
            &job_id,
            record.revision,
            evohime_local_storage::image_generation_store::ImageJobState::Queued,
            &record.snapshot_json,
            None,
            None,
            image_now_ms(),
        )
        .await?
        {
            drop(permit);
            return Err(ImageGenerationError::Persistence);
        }
        if token.is_cancelled() {
            let _ = transition_job(
                &self.journal,
                &job_id,
                record.revision + 1,
                evohime_local_storage::image_generation_store::ImageJobState::Cancelled,
                &record.snapshot_json,
                None,
                Some("cancelled_before_dispatch"),
                image_now_ms(),
            )
            .await?;
            drop(permit);
            return self
                .get_job(client_id, &job_id)
                .await?
                .ok_or(ImageGenerationError::Persistence);
        }
        let input_bytes = match self
            .load_input_artifacts(client_id, &input_specs, request.mask_image.as_ref())
            .await
        {
            Ok(bytes) => bytes,
            Err(error) => {
                let _ = transition_job(
                    &self.journal,
                    &job_id,
                    record.revision + 1,
                    evohime_local_storage::image_generation_store::ImageJobState::Failed,
                    &record.snapshot_json,
                    None,
                    Some(error.reason_code()),
                    image_now_ms(),
                )
                .await?;
                drop(permit);
                return Err(error);
            }
        };
        let provider_request = evohime_model_gateway::ImageProviderRequest {
            model: model_id.clone(),
            operation: request.operation,
            prompt: String::new(),
            width: request.width,
            height: request.height,
            count: request.count,
            mime_type: request.mime_type.clone(),
            required_privacy: evohime_model_gateway::PrivacyClass::Restricted,
            allow_cloud: request.allow_cloud,
            input_images: Vec::new(),
            mask_image: None,
        };
        if gateway
            .preflight_image_output_for_model(
                &route_id,
                Some(capability.capability_epoch),
                &provider_request,
            )
            .await
            .is_err()
        {
            let reason = "image_route_preflight_rejected";
            let _ = transition_job(
                &self.journal,
                &job_id,
                record.revision + 1,
                evohime_local_storage::image_generation_store::ImageJobState::Failed,
                &record.snapshot_json,
                None,
                Some(reason),
                image_now_ms(),
            )
            .await?;
            drop(permit);
            return Err(ImageGenerationError::Unsupported(reason));
        }
        if !transition_job(
            &self.journal,
            &job_id,
            record.revision + 1,
            evohime_local_storage::image_generation_store::ImageJobState::Dispatched,
            &record.snapshot_json,
            None,
            None,
            image_now_ms(),
        )
        .await?
        {
            drop(permit);
            return Err(ImageGenerationError::Persistence);
        }
        let validated = match self
            .generate_via_service(
                &route_id,
                &model_id,
                request.allow_cloud,
                &request,
                capability.capability_epoch,
                &input_bytes,
                mask_index,
            )
            .await
        {
            Ok(outputs) if !token.is_cancelled() => outputs,
            Ok(_) => {
                let _ = transition_job(
                    &self.journal,
                    &job_id,
                    record.revision + 2,
                    evohime_local_storage::image_generation_store::ImageJobState::UnknownOutcome,
                    &record.snapshot_json,
                    None,
                    Some("provider_outcome_unknown"),
                    image_now_ms(),
                )
                .await?;
                drop(permit);
                return Err(ImageGenerationError::UnknownOutcome);
            }
            Err(ImageGenerationError::Unsupported(reason)) => {
                let _ = transition_job(
                    &self.journal,
                    &job_id,
                    record.revision + 2,
                    evohime_local_storage::image_generation_store::ImageJobState::Failed,
                    &record.snapshot_json,
                    None,
                    Some(reason),
                    image_now_ms(),
                )
                .await?;
                drop(permit);
                return Err(ImageGenerationError::Unsupported(reason));
            }
            Err(ImageGenerationError::InvalidRequest(reason)) => {
                let _ = transition_job(
                    &self.journal,
                    &job_id,
                    record.revision + 2,
                    evohime_local_storage::image_generation_store::ImageJobState::Failed,
                    &record.snapshot_json,
                    None,
                    Some(reason),
                    image_now_ms(),
                )
                .await?;
                drop(permit);
                return Err(ImageGenerationError::InvalidRequest(reason));
            }
            Err(_) => {
                let _ = transition_job(
                    &self.journal,
                    &job_id,
                    record.revision + 2,
                    evohime_local_storage::image_generation_store::ImageJobState::UnknownOutcome,
                    &record.snapshot_json,
                    None,
                    Some("provider_outcome_unknown"),
                    image_now_ms(),
                )
                .await?;
                drop(permit);
                return Err(ImageGenerationError::UnknownOutcome);
            }
        };
        if validated.len() != usize::from(request.count) {
            let _ = transition_job(
                &self.journal,
                &job_id,
                record.revision + 2,
                evohime_local_storage::image_generation_store::ImageJobState::Failed,
                &record.snapshot_json,
                None,
                Some("provider_output_count_mismatch"),
                image_now_ms(),
            )
            .await?;
            drop(permit);
            return Err(ImageGenerationError::InvalidRequest(
                "provider_output_count_mismatch",
            ));
        }
        let mut checked = Vec::with_capacity(validated.len());
        let mut total_output_bytes = 0usize;
        for output in validated {
            total_output_bytes = total_output_bytes.saturating_add(output.bytes.len());
            if output.bytes.len() as u64 > capability.max_bytes.min(MAX_OUTPUT_BYTES as u64)
                || total_output_bytes
                    > capability.max_bytes.min(MAX_TOTAL_OUTPUT_BYTES as u64) as usize
            {
                let _ = transition_job(
                    &self.journal,
                    &job_id,
                    record.revision + 2,
                    evohime_local_storage::image_generation_store::ImageJobState::Failed,
                    &record.snapshot_json,
                    None,
                    Some("provider_output_bytes_limit"),
                    image_now_ms(),
                )
                .await?;
                drop(permit);
                return Err(ImageGenerationError::InvalidRequest(
                    "provider_output_bytes_limit",
                ));
            }
            if !capability.mime_types.contains(&output.mime_type)
                || ImageMimeType::parse(&output.mime_type).is_none()
                || (request.width > 0 && output.width != request.width)
                || (request.height > 0 && output.height != request.height)
                || output.width > capability.max_width.min(MAX_DIMENSION)
                || output.height > capability.max_height.min(MAX_DIMENSION)
                || u64::from(output.width).saturating_mul(u64::from(output.height))
                    > capability.max_pixels.min(MAX_PIXELS)
            {
                let _ = transition_job(
                    &self.journal,
                    &job_id,
                    record.revision + 2,
                    evohime_local_storage::image_generation_store::ImageJobState::Failed,
                    &record.snapshot_json,
                    None,
                    Some("provider_output_validation_failed"),
                    image_now_ms(),
                )
                .await?;
                drop(permit);
                return Err(ImageGenerationError::InvalidRequest(
                    "provider_output_validation_failed",
                ));
            }
            checked.push(ValidatedImage {
                mime_type: ImageMimeType::parse(&output.mime_type).unwrap_or(ImageMimeType::Png),
                width: output.width,
                height: output.height,
                sha256: hex::encode(Sha256::digest(&output.bytes)),
                bytes: output.bytes,
            });
        }
        let validated = checked;
        let publication = {
            let database = self.journal.database().lock().await;
            let store =
                evohime_local_storage::domains::workflow::ArtifactStore::new(database.connection());
            let batch = validated
                .iter()
                .map(
                    |image| evohime_local_storage::domains::workflow::BinaryArtifactInput {
                        kind: ARTIFACT_KIND,
                        task_id: client_id,
                        owner_task_id: client_id,
                        content: &image.bytes,
                        privacy: evohime_context_budget::item::Privacy::Workspace,
                    },
                )
                .collect::<Vec<_>>();
            store.offload_bytes_batch(&batch, image_now_ms())
        };
        let output_refs = match publication {
            Ok(references) => references,
            Err(_) => {
                let _ = transition_job(
                    &self.journal,
                    &job_id,
                    record.revision + 2,
                    evohime_local_storage::image_generation_store::ImageJobState::Failed,
                    &record.snapshot_json,
                    None,
                    Some("artifact_publication_failed"),
                    image_now_ms(),
                )
                .await;
                drop(permit);
                return Err(ImageGenerationError::ArtifactPublication);
            }
        };
        let result_json = serde_json::to_vec(&serde_json::json!({
            "artifacts": output_refs.iter().zip(validated.iter()).map(|(reference,image)| serde_json::json!({
                "locator": reference.locator,
                "content_hash": reference.content_hash,
                "mime_type": image.mime_type.as_str(),
                "width": image.width,
                "height": image.height,
                "sha256": image.sha256,
            })).collect::<Vec<_>>(),
        }))
        .map_err(|_| ImageGenerationError::Persistence)?;
        if !transition_job(
            &self.journal,
            &job_id,
            record.revision + 2,
            evohime_local_storage::image_generation_store::ImageJobState::Completed,
            &record.snapshot_json,
            Some(&result_json),
            None,
            image_now_ms(),
        )
        .await?
        {
            drop(permit);
            return Err(ImageGenerationError::Persistence);
        }
        drop(permit);
        self.get_job(client_id, &job_id)
            .await?
            .ok_or(ImageGenerationError::Persistence)
    }
}

fn verify_published_artifacts(
    store: &evohime_local_storage::domains::workflow::ArtifactStore<'_>,
    owner_id: &str,
    result_json: Option<&[u8]>,
) -> bool {
    let Some(artifacts) = result_json
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok())
        .and_then(|result| result.get("artifacts").cloned())
        .and_then(|artifacts| artifacts.as_array().cloned())
        .filter(|artifacts| !artifacts.is_empty() && artifacts.len() <= MAX_OUTPUT_COUNT as usize)
    else {
        return false;
    };
    for artifact in artifacts {
        let Some(locator) = artifact.get("locator").and_then(serde_json::Value::as_str) else {
            return false;
        };
        let Some(expected_content_hash) = artifact
            .get("content_hash")
            .and_then(serde_json::Value::as_str)
        else {
            return false;
        };
        let Some(expected_sha256) = artifact.get("sha256").and_then(serde_json::Value::as_str)
        else {
            return false;
        };
        let Ok(Some(reference)) = store.get_ref(locator) else {
            return false;
        };
        if reference.task_id != owner_id || reference.content_hash != expected_content_hash {
            return false;
        }
        let Ok(bytes) = store.read_bytes_bounded(
            locator,
            owner_id,
            &[],
            ARTIFACT_KIND,
            image_now_ms(),
            MAX_OUTPUT_BYTES as u64,
        ) else {
            return false;
        };
        if hex::encode(Sha256::digest(bytes)) != expected_sha256 {
            return false;
        }
    }
    true
}

fn project_record(
    record: evohime_local_storage::image_generation_store::ImageJobRecord,
) -> ImageJobProjection {
    ImageJobProjection {
        job_id: record.job_id,
        state: record.state.as_str().into(),
        revision: record.revision,
        request_hash: record.request_hash,
        snapshot_json: record.snapshot_json,
        result_json: record
            .result_json
            .as_deref()
            .and_then(|bytes| serde_json::from_slice(bytes).ok()),
        error_code: record.error_code,
    }
}

fn collect_input_specs(
    request: &ImageGenerationRequest,
) -> Result<Vec<&ImageArtifactInput>, ImageGenerationError> {
    if request.idempotency_key.trim().is_empty()
        || request.idempotency_key.len() > 128
        || request.prompt.trim().is_empty()
        || request.prompt.len() > MAX_PROMPT_BYTES
        || ((request.width == 0) != (request.height == 0))
        || request.width > MAX_DIMENSION
        || request.height > MAX_DIMENSION
        || (request.width > 0
            && u64::from(request.width).saturating_mul(u64::from(request.height)) > MAX_PIXELS)
        || request.count == 0
        || request.count > MAX_OUTPUT_COUNT
        || ImageMimeType::parse(&request.mime_type).is_none()
        || request.input_images.len() > MAX_INPUT_IMAGES
    {
        return Err(ImageGenerationError::InvalidRequest("request_bounds"));
    }
    let valid_inputs = match request.operation {
        ImageOutputOperation::Generate => {
            request.input_images.is_empty() && request.mask_image.is_none()
        }
        ImageOutputOperation::Edit => {
            request.input_images.len() == 1 && request.mask_image.is_none()
        }
        ImageOutputOperation::MaskEdit => {
            request.input_images.len() == 1 && request.mask_image.is_some()
        }
    };
    if !valid_inputs {
        return Err(ImageGenerationError::InvalidRequest(
            "operation_input_mismatch",
        ));
    }
    for input in request.input_images.iter().chain(request.mask_image.iter()) {
        artifact_locator_hash(&input.locator)?;
    }
    Ok(request.input_images.iter().collect())
}

fn artifact_locator_hash(locator: &str) -> Result<String, ImageGenerationError> {
    let body = locator
        .strip_prefix("artifact://")
        .ok_or(ImageGenerationError::InvalidRequest(
            "input_artifact_ref_invalid",
        ))?;
    let (owner, hash) = body
        .rsplit_once('/')
        .ok_or(ImageGenerationError::InvalidRequest(
            "input_artifact_ref_invalid",
        ))?;
    if owner.trim().is_empty()
        || hash.len() != 64
        || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(ImageGenerationError::InvalidRequest(
            "input_artifact_ref_invalid",
        ));
    }
    Ok(hash.to_ascii_lowercase())
}

type ImageArtifactCacheKey = (String, String, u64, usize);

struct CachedImageArtifact {
    bytes: std::sync::Arc<Vec<u8>>,
    accessed_at: std::time::Instant,
}

struct ActiveImageJobGuard {
    active: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, ActiveImageJob>>>,
    job_id: String,
}

struct ActiveImageJob {
    client_id: String,
    cancellation: tokio_util::sync::CancellationToken,
}

impl Drop for ActiveImageJobGuard {
    fn drop(&mut self) {
        if let Ok(mut active) = self.active.lock() {
            active.remove(&self.job_id);
        }
    }
}

// These independently optional values mirror the atomic journal transition
// columns; keeping them explicit prevents accidental omission/defaulting.
#[allow(clippy::too_many_arguments)]
async fn transition_job(
    journal: &crate::EventJournal,
    job_id: &str,
    expected_revision: u64,
    state: evohime_local_storage::image_generation_store::ImageJobState,
    snapshot_json: &[u8],
    result_json: Option<&[u8]>,
    error_code: Option<&str>,
    now_ms: i64,
) -> Result<bool, ImageGenerationError> {
    let database = journal.database().lock().await;
    evohime_local_storage::domains::image_generation::ImageGenerationStore::new(
        database.connection(),
    )
    .transition(
        job_id,
        expected_revision,
        state,
        snapshot_json,
        result_json,
        error_code,
        now_ms,
    )
    .map_err(|_| ImageGenerationError::Persistence)
}

impl ImageGenerationError {
    /// Stable redacted error code suitable for authenticated IPC projections.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidRequest(_) => "invalid_request",
            Self::Unsupported(_) => "unsupported",
            Self::Persistence => "storage_error",
            Self::UnknownOutcome => "unknown_outcome",
            Self::ArtifactPublication => "artifact_publication_failed",
        }
    }

    fn reason_code(&self) -> &'static str {
        match self {
            Self::InvalidRequest(reason) | Self::Unsupported(reason) => reason,
            Self::Persistence => "storage_error",
            Self::UnknownOutcome => "provider_outcome_unknown",
            Self::ArtifactPublication => "artifact_publication_failed",
        }
    }
}

fn image_now_ms() -> i64 {
    crate::task_memory::now_millis().min(i64::MAX as u64) as i64
}
