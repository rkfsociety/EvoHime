//! Provider-side execution of image generation for Core (plan 203.1).
//!
//! The durable job ledger, artifact store, and admission control stay in
//! Core: this module only executes one admitted provider request against its
//! own `ModelGateway` and validates the returned images. Prompts and image
//! bytes exist only for the duration of the invocation.
//!
//! Image bytes never travel inside the service frame: a frame is capped at
//! `1 MiB` while one accepted picture may be `8 MiB`, and base64 inside JSON
//! adds another third. Both directions therefore use the contract spool:
//! Core passes `spool_dir` plus [`evohime_service_contract::spool::SpoolBlobRef`]
//! descriptors, the service reads the inputs from there and writes the
//! validated results back into the same directory.

use evohime_model_gateway::{
    provider_contract::{ImageOutputOperation, ImageProviderRequest},
    ModelGateway, ModelGatewayConfig, PrivacyClass,
};
use evohime_service_contract::{
    spool::{read_spool_blob, write_spool_blob, SpoolBlobRef, MAX_SPOOL_BLOBS},
    ServiceContractError,
};
use serde::{Deserialize, Serialize};

/// Stable reason code: the route's image capability changed or vanished.
pub const REASON_CAPABILITY_STALE: &str = "image_capability_or_route_stale";
/// Stable reason code: an output image failed bounded decode validation.
pub const REASON_OUTPUT_DECODE_FAILED: &str = "provider_output_decode_failed";
/// Stable reason code: provider returned more bytes than the bound allows.
pub const REASON_OUTPUT_BYTES_LIMIT: &str = "provider_output_bytes_limit";
/// Stable reason code: provider returned a different output count.
pub const REASON_OUTPUT_COUNT_MISMATCH: &str = "provider_output_count_mismatch";
/// Stable reason code: decoded output does not match the requested shape.
pub const REASON_OUTPUT_VALIDATION_FAILED: &str = "provider_output_validation_failed";
/// Stable reason code: the provider request failed without a safe answer.
pub const REASON_OUTCOME_UNKNOWN: &str = "provider_outcome_unknown";
/// Stable reason code: the request did not name a usable spool directory.
pub const REASON_SPOOL_UNAVAILABLE: &str = "media_spool_unavailable";

/// Maximum encoded provider response per image.
pub const MAX_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
/// Maximum aggregate encoded provider response per request.
pub const MAX_TOTAL_OUTPUT_BYTES: usize = MAX_OUTPUT_BYTES * 4;
/// Maximum provider execution deadline accepted by the service.
pub const MAX_PROVIDER_DEADLINE_MS: u64 = 120_000;

/// One input image referenced by an admitted Core job.
///
/// Either a spool blob (current protocol) or inline base64 (legacy Core that
/// still predates the spool). A service update can therefore land before or
/// after the Core update without breaking image generation outright.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceImageInput {
    /// Caller-declared MIME type of the encoded bytes.
    pub mime_type: String,
    /// Blob inside the request spool directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<SpoolBlobRef>,
    /// Legacy inline bytes from a Core build without spool support.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes_base64: Option<String>,
}

impl ServiceImageInput {
    /// Creates an input that references a blob in the invocation spool.
    pub fn from_blob(mime_type: impl Into<String>, blob: SpoolBlobRef) -> Self {
        Self {
            mime_type: mime_type.into(),
            blob: Some(blob),
            bytes_base64: None,
        }
    }
}

/// One admitted image-generation request dispatched by Core.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageGenerationServiceRequest {
    /// Provider route selected by Core's gateway.
    pub route: String,
    /// Exact provider-confirmed image model selected by Core settings.
    #[serde(default)]
    pub model: String,
    /// Core-authorized cloud dispatch for this explicitly requested image call.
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
    /// Bounded provider deadline.
    #[serde(default)]
    pub deadline_ms: Option<u64>,
    /// Provider capability epoch Core snapshotted at admission.
    #[serde(default)]
    pub capability_epoch: Option<u64>,
    /// Existing images; Generate requires none, Edit/MaskEdit require one.
    #[serde(default)]
    pub input_images: Vec<ServiceImageInput>,
    /// Optional mask image; required exactly for MaskEdit.
    #[serde(default)]
    pub mask_image: Option<ServiceImageInput>,
}

/// One validated provider output returned to Core for publication.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceImageOutput {
    /// Canonical MIME type verified against the decoded container.
    pub mime_type: String,
    /// Decoded width in pixels.
    pub width: u32,
    /// Decoded height in pixels.
    pub height: u32,
    /// Validated image bytes written into the request spool directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<SpoolBlobRef>,
    /// Legacy inline bytes for a Core build without spool support.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes_base64: Option<String>,
}

fn invalid(reason: &'static str) -> ServiceContractError {
    ServiceContractError::invalid_input(reason)
}

/// Input bytes for one image: a spool blob when the caller supports it, else the
/// legacy inline base64 payload.
fn decode_image(
    spool_dir: Option<&std::path::Path>,
    input: &ServiceImageInput,
) -> Result<Vec<u8>, ServiceContractError> {
    if let Some(blob) = &input.blob {
        let Some(spool_dir) = spool_dir else {
            return Err(invalid(REASON_SPOOL_UNAVAILABLE));
        };
        return read_spool_blob(spool_dir, blob).map_err(|_| invalid(REASON_OUTPUT_DECODE_FAILED));
    }
    let Some(encoded) = input.bytes_base64.as_deref() else {
        return Err(invalid(REASON_OUTPUT_DECODE_FAILED));
    };
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| invalid(REASON_OUTPUT_DECODE_FAILED))
}

/// Decoded input images and the optional mask for one provider dispatch.
type DecodedOperationInputs = (Vec<Vec<u8>>, Option<Vec<u8>>);

fn operation_inputs(
    spool_dir: Option<&std::path::Path>,
    operation: ImageOutputOperation,
    request: &ImageGenerationServiceRequest,
) -> Result<DecodedOperationInputs, ServiceContractError> {
    if request.prompt.trim().is_empty() || request.prompt.len() > 8 * 1024 {
        return Err(invalid(REASON_OUTPUT_VALIDATION_FAILED));
    }
    if request.input_images.len() + usize::from(request.mask_image.is_some()) > MAX_SPOOL_BLOBS {
        return Err(invalid(REASON_OUTPUT_VALIDATION_FAILED));
    }
    let input_images = request
        .input_images
        .iter()
        .map(|input| decode_image(spool_dir, input))
        .collect::<Result<Vec<_>, _>>()?;
    let mask_image = request
        .mask_image
        .as_ref()
        .map(|input| decode_image(spool_dir, input))
        .transpose()?;
    let shape_ok = match operation {
        ImageOutputOperation::Generate => input_images.is_empty() && mask_image.is_none(),
        ImageOutputOperation::Edit => input_images.len() == 1 && mask_image.is_none(),
        ImageOutputOperation::MaskEdit => input_images.len() == 1 && mask_image.is_some(),
    };
    if !shape_ok {
        return Err(invalid(REASON_OUTPUT_VALIDATION_FAILED));
    }
    Ok((input_images, mask_image))
}

/// Runs one admitted image request against the service's own gateway.
///
/// Every invocation builds a fresh gateway from the current environment, so
/// a provider key saved by the shell applies to the next run without any
/// state to invalidate. The route name is chosen by Core; the provider
/// credential never travels in the payload. `spool_dir` is created and owned by
/// Core for exactly this invocation, so the validated outputs are written there
/// instead of the frame; a `None` spool means a legacy Core build, whose
/// payload carries the bytes inline and expects them back inline.
pub fn run_image_generation(
    spool_dir: Option<&std::path::Path>,
    request: ImageGenerationServiceRequest,
) -> Result<Vec<ServiceImageOutput>, ServiceContractError> {
    let config = ModelGatewayConfig::from_env()
        .map_err(|error| ServiceContractError::unavailable(error.to_string()))?;
    let route_config = config
        .routes
        .get(&request.route)
        .cloned()
        .ok_or_else(|| invalid(REASON_CAPABILITY_STALE))?;
    let single = ModelGatewayConfig {
        default_route: request.route.clone(),
        routes: std::collections::HashMap::from([(request.route.clone(), route_config)]),
    };
    let gateway = ModelGateway::from_config(&single)
        .map_err(|error| ServiceContractError::unavailable(error.to_string()))?;
    let model = if request.model.trim().is_empty() {
        gateway
            .route_model_name(&request.route)
            .map_err(|_| invalid(REASON_CAPABILITY_STALE))?
            .to_owned()
    } else {
        request.model.clone()
    };
    let deadline_ms = request
        .deadline_ms
        .unwrap_or(MAX_PROVIDER_DEADLINE_MS)
        .clamp(1, MAX_PROVIDER_DEADLINE_MS);
    let (input_images, mask_image) = operation_inputs(spool_dir, request.operation, &request)?;
    let provider_request = ImageProviderRequest {
        model: model.clone(),
        operation: request.operation,
        prompt: request.prompt,
        width: request.width,
        height: request.height,
        count: request.count,
        mime_type: request.mime_type.clone(),
        required_privacy: PrivacyClass::Restricted,
        allow_cloud: request.allow_cloud,
        input_images,
        mask_image,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            ServiceContractError::unavailable(format!("failed to build runtime: {error}"))
        })?;
    let dispatch = async {
        let capability = gateway
            .image_output_capability_for_model(&request.route, &model)
            .await
            .map_err(|_| invalid(REASON_CAPABILITY_STALE))?
            .ok_or_else(|| invalid(REASON_CAPABILITY_STALE))?;
        let outputs = match tokio::time::timeout(
            std::time::Duration::from_millis(deadline_ms),
            gateway.generate_image_for_route_at_epoch(
                &request.route,
                request.capability_epoch,
                provider_request,
            ),
        )
        .await
        {
            Ok(Ok(outputs)) => outputs,
            Ok(Err(
                evohime_model_gateway::providers::ProviderError::ImageCapabilityStale
                | evohime_model_gateway::providers::ProviderError::ImagePreflightRejected,
            )) => return Err(invalid(REASON_CAPABILITY_STALE)),
            Ok(Err(_)) | Err(_) => return Err(invalid(REASON_OUTCOME_UNKNOWN)),
        };
        Ok((outputs, capability))
    };
    let (outputs, capability) = runtime.block_on(dispatch)?;
    if outputs.len() != usize::from(request.count) {
        return Err(invalid(REASON_OUTPUT_COUNT_MISMATCH));
    }
    let mut total_output_bytes = 0usize;
    let mut validated = Vec::with_capacity(outputs.len());
    if outputs.len() > MAX_SPOOL_BLOBS {
        return Err(invalid(REASON_OUTPUT_COUNT_MISMATCH));
    }
    for (index, output) in outputs.into_iter().enumerate() {
        total_output_bytes = total_output_bytes.saturating_add(output.bytes.len());
        if output.bytes.len() as u64 > capability.max_bytes.min(MAX_OUTPUT_BYTES as u64)
            || total_output_bytes > capability.max_bytes.min(MAX_TOTAL_OUTPUT_BYTES as u64) as usize
        {
            return Err(invalid(REASON_OUTPUT_BYTES_LIMIT));
        }
        let image = crate::image_validation::validate_output(&output.mime_type, output.bytes)
            .map_err(|_| invalid(REASON_OUTPUT_DECODE_FAILED))?;
        if !capability
            .mime_types
            .iter()
            .any(|mime_type| mime_type == image.mime_type.as_str())
            || (request.width > 0 && image.width != request.width)
            || (request.height > 0 && image.height != request.height)
            || image.width > capability.max_width
            || image.height > capability.max_height
            || u64::from(image.width).saturating_mul(u64::from(image.height))
                > capability.max_pixels
        {
            return Err(invalid(REASON_OUTPUT_VALIDATION_FAILED));
        }
        // Имя детерминировано и уникально внутри каталога вызова: Core не
        // переиспользует каталог, а `create_new` отверг бы чужой файл.
        let bytes = match spool_dir {
            Some(spool_dir) => {
                let name = format!("output-{index}.image");
                let blob = write_spool_blob(spool_dir, &name, &image.bytes)
                    .map_err(|_| invalid(REASON_SPOOL_UNAVAILABLE))?;
                (Some(blob), None)
            }
            None => {
                use base64::Engine;
                (
                    None,
                    Some(base64::engine::general_purpose::STANDARD.encode(&image.bytes)),
                )
            }
        };
        validated.push(ServiceImageOutput {
            mime_type: image.mime_type.as_str().to_owned(),
            width: image.width,
            height: image.height,
            blob: bytes.0,
            bytes_base64: bytes.1,
        });
    }
    Ok(validated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use evohime_service_contract::spool::write_spool_blob;

    /// Отдельный каталог вызова: как и настоящий спул, он принадлежит ровно
    /// одному исполнению.
    fn spool_dir(label: &str) -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or_default();
        let path = std::env::temp_dir().join(format!(
            "evohime-media-spool-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("spool dir");
        path
    }

    fn input_at(dir: &std::path::Path, name: &str, bytes: &[u8]) -> ServiceImageInput {
        ServiceImageInput::from_blob(
            "image/png",
            write_spool_blob(dir, name, bytes).expect("input blob"),
        )
    }

    fn base_request() -> ImageGenerationServiceRequest {
        ImageGenerationServiceRequest {
            route: "test-route".to_owned(),
            model: "test-image".to_owned(),
            allow_cloud: false,
            operation: ImageOutputOperation::Generate,
            prompt: "a single pixel".to_owned(),
            width: 1,
            height: 1,
            count: 1,
            mime_type: "image/png".to_owned(),
            deadline_ms: None,
            capability_epoch: None,
            input_images: Vec::new(),
            mask_image: None,
        }
    }

    /// Generate допускает ровно ноль входных изображений и без маски.
    #[test]
    fn generate_rejects_inputs_and_mask() {
        let dir = spool_dir("generate-shape");
        let mut request = base_request();
        request
            .input_images
            .push(input_at(&dir, "input-0.image", b"png"));
        assert!(matches!(
            operation_inputs(Some(dir.as_path()), request.operation, &request),
            Err(error) if error.message == REASON_OUTPUT_VALIDATION_FAILED
        ));
        let mut request = base_request();
        request.mask_image = Some(input_at(&dir, "mask-0.image", b"png"));
        assert!(matches!(
            operation_inputs(Some(dir.as_path()), request.operation, &request),
            Err(error) if error.message == REASON_OUTPUT_VALIDATION_FAILED
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// MaskEdit требует ровно один вход и маску; Edit — один вход без маски.
    #[test]
    fn edit_and_mask_edit_enforce_their_input_shape() {
        let dir = spool_dir("edit-shape");
        let input = input_at(&dir, "input-0.image", b"not-a-real-png");
        let mask = input_at(&dir, "mask-0.image", b"not-a-real-png");
        let mut request = base_request();
        request.operation = ImageOutputOperation::MaskEdit;
        request.input_images.push(input.clone());
        assert!(matches!(
            operation_inputs(Some(dir.as_path()), request.operation, &request),
            Err(error) if error.message == REASON_OUTPUT_VALIDATION_FAILED
        ));
        request.mask_image = Some(mask);
        assert!(operation_inputs(Some(dir.as_path()), request.operation, &request).is_ok());
        request.mask_image = None;
        request.operation = ImageOutputOperation::Edit;
        assert!(operation_inputs(Some(dir.as_path()), request.operation, &request).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Битый или подменённый входной файл — отказ, а не тихий пропуск.
    #[test]
    fn malformed_input_blob_fails_closed() {
        let dir = spool_dir("input-tamper");
        let mut request = base_request();
        request.operation = ImageOutputOperation::Edit;
        let mut input = input_at(&dir, "input-0.image", b"valid-bytes");
        let blob = input.blob.as_mut().expect("spool reference");
        blob.sha256 = "0".repeat(64);
        request.input_images.push(input.clone());
        assert!(matches!(
            operation_inputs(Some(dir.as_path()), request.operation, &request),
            Err(error) if error.message == REASON_OUTPUT_DECODE_FAILED
        ));
        let mut missing = input.clone();
        let blob = missing.blob.as_mut().expect("spool reference");
        blob.name = "absent.image".to_owned();
        blob.sha256 = evohime_service_contract::spool::spool_sha256_hex(b"valid-bytes");
        request.input_images = vec![missing];
        assert!(matches!(
            operation_inputs(Some(dir.as_path()), request.operation, &request),
            Err(error) if error.message == REASON_OUTPUT_DECODE_FAILED
        ));
        // Ссылка без каталога обмена — явный отказ, а не молчаливое чтение.
        assert!(matches!(
            operation_inputs(None, request.operation, &request),
            Err(error) if error.message == REASON_SPOOL_UNAVAILABLE
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ядро без поддержки спула присылает байты внутри кадра, и сервис обязан
    /// их принять: так обновление модуля не ломает старую установку.
    #[test]
    fn legacy_inline_payload_is_still_accepted() {
        use base64::Engine;
        let request = ImageGenerationServiceRequest {
            route: "test-route".to_owned(),
            model: "test-image".to_owned(),
            allow_cloud: false,
            operation: ImageOutputOperation::Edit,
            input_images: vec![ServiceImageInput {
                mime_type: "image/png".to_owned(),
                blob: None,
                bytes_base64: Some(
                    base64::engine::general_purpose::STANDARD.encode(b"legacy-bytes"),
                ),
            }],
            ..base_request()
        };
        let (images, mask) = operation_inputs(None, request.operation, &request)
            .expect("legacy inline payload is accepted");
        assert_eq!(images, vec![b"legacy-bytes".to_vec()]);
        assert!(mask.is_none());
    }

    /// Неизвестный маршрут — «capability stale»: ядро обязано снять снапшот
    /// возможности заново, а не ретраить вслепую.
    #[test]
    fn unknown_route_fails_as_stale_capability() {
        let dir = spool_dir("unknown-route");
        assert!(
            matches!(
                run_image_generation(Some(dir.as_path()), base_request()),
                Err(error) if error.message == REASON_CAPABILITY_STALE
            ) || {
                // В тестовом окружении provider env может отсутствовать целиком —
                // тогда отказ приходит как недоступность конфигурации.
                matches!(
                    run_image_generation(Some(dir.as_path()), base_request()),
                    Err(error) if error.code == evohime_service_contract::ServiceErrorCode::Unavailable
                )
            }
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Пустой промпт отклоняется до обращения к провайдеру.
    #[test]
    fn empty_prompt_is_rejected_before_any_provider_call() {
        let dir = spool_dir("empty-prompt");
        let mut request = base_request();
        request.prompt = "   ".to_owned();
        assert!(matches!(
            operation_inputs(Some(dir.as_path()), request.operation, &request),
            Err(error) if error.message == REASON_OUTPUT_VALIDATION_FAILED
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
