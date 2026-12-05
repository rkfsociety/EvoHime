//! Provider-confirmed image-model discovery and bounded image API helpers.

use crate::config::LiteRouterConfig;
use crate::provider_contract::{
    ExecutionClass, ImageOutputCapability, ImageOutputModel, ImageOutputOperation,
    ImageProviderRequest, ProviderImageOutput,
};
use crate::providers::ProviderError;
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};

const MAX_IMAGE_MODEL_ENTRIES: usize = 4_096;
const MAX_ENCODED_IMAGE_BYTES: usize = 12 * 1024 * 1024;
const MAX_DECODED_IMAGE_BYTES: usize = 8 * 1024 * 1024;

/// A bounded capability for a provider that exposes the shared image API.
pub fn shared_image_capability(provenance: &str) -> ImageOutputCapability {
    ImageOutputCapability {
        schema_version: "image-output-capability/v1".into(),
        provenance: provenance.to_owned(),
        capability_epoch: crate::PROVIDER_CAPABILITY_CONTRACT_EPOCH,
        operations: vec![ImageOutputOperation::Generate],
        mime_types: vec!["image/png".into(), "image/jpeg".into()],
        privacy_boundary: crate::PrivacyClass::Restricted,
        execution_class: ExecutionClass::Cloud,
        max_bytes: 8 * 1024 * 1024,
        max_width: 4096,
        max_height: 4096,
        max_pixels: 16 * 1024 * 1024,
        max_outputs: 1,
    }
}
/// A bounded capability for the official OpenAI Images API.
pub fn openai_image_capability() -> ImageOutputCapability {
    ImageOutputCapability {
        provenance: "openai-images-api/v1".into(),
        ..shared_image_capability("openai-images-api/v1")
    }
}

fn provider_model_capability(provenance: &str) -> ImageOutputCapability {
    shared_image_capability(provenance)
}

/// Returns the curated GPT Image models exposed by the official OpenAI Images API.
pub fn openai_image_models() -> Vec<ImageOutputModel> {
    [
        ("gpt-image-1-mini", "GPT Image 1 Mini"),
        ("gpt-image-1.5", "GPT Image 1.5"),
        ("gpt-image-2", "GPT Image 2"),
        ("gpt-image-2-2026-04-21", "GPT Image 2 (2026-04-21)"),
        ("gpt-image-2.5-sunburst", "GPT Image 2.5 Sunburst"),
        (
            "gpt-image-2.5-sunburst-2026-09-08",
            "GPT Image 2.5 Sunburst (2026-09-08)",
        ),
        ("gpt-image-2.5-flare", "GPT Image 2.5 Flare"),
        (
            "gpt-image-2.5-flare-2026-09-08",
            "GPT Image 2.5 Flare (2026-09-08)",
        ),
        ("gpt-image-2.6-sunburst", "GPT Image 2.6 Sunburst"),
        ("gpt-image-2.6-flare", "GPT Image 2.6 Flare"),
        ("chatgpt-image-latest", "ChatGPT Image Latest"),
    ]
    .into_iter()
    .map(|(id, name)| ImageOutputModel {
        id: id.into(),
        name: Some(name.into()),
        supported_parameters: vec!["n".into(), "output_format".into(), "size".into()],
        capability: openai_image_capability(),
    })
    .collect()
}

/// Checks whether a configured endpoint is the official OpenAI API host.
pub fn is_official_openai_endpoint(base_url: &str) -> bool {
    reqwest::Url::parse(base_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .is_some_and(|host| host.eq_ignore_ascii_case("api.openai.com"))
}

/// Checks whether an OpenAI-compatible route points at OpenRouter's image API.
pub fn is_openrouter_endpoint(base_url: &str) -> bool {
    reqwest::Url::parse(base_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .is_some_and(|host| host.eq_ignore_ascii_case("openrouter.ai"))
}

/// Fetches only models advertised by a provider's `/images/models` capability endpoint.
pub async fn fetch_shared_image_models(
    client: &Client,
    config: &LiteRouterConfig,
) -> Result<Vec<ImageOutputModel>, ProviderError> {
    let url = format!("{}/images/models", config.base_url.trim_end_matches('/'));
    let response = client
        .get(url)
        .bearer_auth(&config.api_key)
        .send()
        .await
        .map_err(|error| ProviderError::Http(error.to_string()))?;
    let status = response.status();
    if status.as_u16() == 404 || status.as_u16() == 405 {
        return Ok(Vec::new());
    }
    if !status.is_success() {
        return Err(ProviderError::Api(format!(
            "image model catalog request failed with HTTP {}",
            status.as_u16()
        )));
    }
    let body = crate::read_bounded_response(response, "image model catalog").await?;
    parse_shared_image_models(&body)
}

fn parse_shared_image_models(body: &[u8]) -> Result<Vec<ImageOutputModel>, ProviderError> {
    let payload: ImageModelCatalogEnvelope = serde_json::from_slice(body)
        .map_err(|_| ProviderError::Api("image model catalog response is invalid".into()))?;
    if payload.data.len() > MAX_IMAGE_MODEL_ENTRIES {
        return Err(ProviderError::Api(
            "image model catalog contains too many entries".into(),
        ));
    }
    let mut models = payload
        .data
        .into_iter()
        .filter_map(|entry| {
            let id = entry.id.trim();
            if id.is_empty() || id.len() > crate::MAX_MODEL_ID_CHARS {
                return None;
            }
            let mut modalities = entry
                .architecture
                .iter()
                .flat_map(|architecture| architecture.output_modalities.iter().map(String::as_str))
                .chain(
                    entry
                        .output_modalities
                        .iter()
                        .flat_map(OutputModalities::kinds),
                );
            if !modalities.any(|modality| modality == "image") {
                return None;
            }
            Some(ImageOutputModel {
                id: id.to_owned(),
                name: entry.name.filter(|name| name.len() <= 256),
                supported_parameters: entry
                    .output_modalities
                    .iter()
                    .flat_map(OutputModalities::parameter_names)
                    .chain(entry.supported_parameters.into_iter().map(|(key, _)| key))
                    .filter(|name| {
                        !name.trim().is_empty()
                            && name.len() <= 64
                            && name
                                .bytes()
                                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                    })
                    .collect(),
                capability: provider_model_capability("provider-image-model-catalog/v1"),
            })
        })
        .collect::<Vec<_>>();
    models.sort_unstable_by(|left, right| left.id.cmp(&right.id));
    models.dedup_by(|left, right| left.id == right.id);
    Ok(models)
}

#[derive(Deserialize)]
struct ImageModelCatalogEnvelope {
    data: Vec<ImageModelCatalogEntry>,
}

#[derive(Deserialize)]
struct ImageModelCatalogEntry {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    architecture: Option<ImageModelArchitecture>,
    #[serde(default)]
    output_modalities: Option<OutputModalities>,
    #[serde(default)]
    supported_parameters: serde_json::Map<String, Value>,
}

#[derive(Deserialize)]
struct ImageModelArchitecture {
    #[serde(default)]
    output_modalities: Vec<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OutputModalities {
    Names(Vec<String>),
    Descriptors(Vec<OutputModalityDescriptor>),
}

impl OutputModalities {
    fn kinds(&self) -> Box<dyn Iterator<Item = &str> + '_> {
        match self {
            Self::Names(names) => Box::new(names.iter().map(String::as_str)),
            Self::Descriptors(descriptors) => Box::new(
                descriptors
                    .iter()
                    .map(|descriptor| descriptor.kind.as_str()),
            ),
        }
    }

    fn parameter_names(&self) -> Box<dyn Iterator<Item = String> + '_> {
        match self {
            Self::Names(_) => Box::new(std::iter::empty()),
            Self::Descriptors(descriptors) => Box::new(descriptors.iter().flat_map(|descriptor| {
                descriptor
                    .supported_parameters
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
            })),
        }
    }
}

#[derive(Deserialize)]
struct OutputModalityDescriptor {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    supported_parameters: serde_json::Map<String, Value>,
}

/// Generates images through the shared `/images` API and refuses remote URL output.
pub async fn generate_shared_image(
    client: &Client,
    config: &LiteRouterConfig,
    request: ImageProviderRequest,
) -> Result<Vec<ProviderImageOutput>, ProviderError> {
    if request.operation != ImageOutputOperation::Generate
        || !request.input_images.is_empty()
        || request.mask_image.is_some()
        || request.count != 1
        || request.mime_type != "image/png"
        || request.model.trim().is_empty()
    {
        return Err(ProviderError::Config("image_output_unsupported".into()));
    }
    let models = fetch_shared_image_models(client, config).await?;
    let model = models
        .iter()
        .find(|model| model.id == request.model)
        .ok_or(ProviderError::ImageCapabilityStale)?;
    let mut body = json!({
        "model": request.model,
        "prompt": request.prompt,
    });
    if model
        .supported_parameters
        .iter()
        .any(|parameter| parameter == "size")
        && request.width > 0
        && request.height > 0
    {
        body["size"] = json!(format!("{}x{}", request.width, request.height));
    }
    if model
        .supported_parameters
        .iter()
        .any(|parameter| parameter == "output_format")
    {
        body["output_format"] = json!("png");
    }
    let url = format!("{}/images", config.base_url.trim_end_matches('/'));
    let response = client
        .post(url)
        .bearer_auth(&config.api_key)
        .json(&body)
        .send()
        .await
        .map_err(|error| ProviderError::Http(error.to_string()))?;
    if !response.status().is_success() {
        return Err(ProviderError::Api(format!(
            "image generation request failed with HTTP {}",
            response.status().as_u16()
        )));
    }
    let body = crate::read_bounded_response(response, "image generation response").await?;
    decode_image_response(&body, "image/png")
}

/// Generates images using OpenAI's Images API for a confirmed GPT Image model.
pub async fn generate_openai_image(
    client: &Client,
    config: &LiteRouterConfig,
    request: ImageProviderRequest,
) -> Result<Vec<ProviderImageOutput>, ProviderError> {
    if !is_official_openai_endpoint(&config.base_url)
        || request.operation != ImageOutputOperation::Generate
        || !request.input_images.is_empty()
        || request.mask_image.is_some()
        || request.count != 1
        || request.mime_type != "image/png"
        || !openai_image_models()
            .iter()
            .any(|model| model.id == request.model)
    {
        return Err(ProviderError::Config("image_output_unsupported".into()));
    }
    let mut body = json!({
        "model": request.model,
        "prompt": request.prompt,
        "n": request.count,
        "output_format": "png",
    });
    if request.width > 0 && request.height > 0 {
        body["size"] = json!(format!("{}x{}", request.width, request.height));
    }
    let url = format!(
        "{}/images/generations",
        config.base_url.trim_end_matches('/')
    );
    let response = client
        .post(url)
        .bearer_auth(&config.api_key)
        .json(&body)
        .send()
        .await
        .map_err(|error| ProviderError::Http(error.to_string()))?;
    if !response.status().is_success() {
        return Err(ProviderError::Api(format!(
            "image generation request failed with HTTP {}",
            response.status().as_u16()
        )));
    }
    let body = crate::read_bounded_response(response, "image generation response").await?;
    decode_image_response(&body, "image/png")
}

fn decode_image_response(
    body: &[u8],
    default_mime_type: &str,
) -> Result<Vec<ProviderImageOutput>, ProviderError> {
    let response: ImageResponse = serde_json::from_slice(body)
        .map_err(|_| ProviderError::Api("image generation response is invalid".into()))?;
    if response.data.is_empty() || response.data.len() > 4 {
        return Err(ProviderError::Api(
            "image generation response contains an invalid output count".into(),
        ));
    }
    response
        .data
        .into_iter()
        .map(|image| {
            let encoded = image
                .b64_json
                .ok_or_else(|| ProviderError::Api("image output did not include bytes".into()))?;
            let bytes = decode_base64(&encoded)?;
            Ok(ProviderImageOutput {
                mime_type: image
                    .media_type
                    .unwrap_or_else(|| default_mime_type.to_owned()),
                bytes,
            })
        })
        .collect()
}

fn decode_base64(encoded: &str) -> Result<Vec<u8>, ProviderError> {
    if encoded.is_empty() || encoded.len() > MAX_ENCODED_IMAGE_BYTES {
        return Err(ProviderError::Api(
            "image output encoding is invalid".into(),
        ));
    }
    let (chunks, remainder) = encoded.as_bytes().as_chunks::<4>();
    if !remainder.is_empty() {
        return Err(ProviderError::Api(
            "image output encoding is invalid".into(),
        ));
    }
    let mut output = Vec::with_capacity(encoded.len().saturating_mul(3) / 4);
    for (index, chunk) in chunks.iter().enumerate() {
        let last = index + 1 == encoded.len() / 4;
        let a = base64_value(chunk[0])?;
        let b = base64_value(chunk[1])?;
        let c_padding = chunk[2] == b'=';
        let d_padding = chunk[3] == b'=';
        if c_padding && !d_padding || (!last && (c_padding || d_padding)) {
            return Err(ProviderError::Api(
                "image output encoding is invalid".into(),
            ));
        }
        let c = if c_padding {
            0
        } else {
            base64_value(chunk[2])?
        };
        let d = if d_padding {
            0
        } else {
            base64_value(chunk[3])?
        };
        let value =
            (u32::from(a) << 18) | (u32::from(b) << 12) | (u32::from(c) << 6) | u32::from(d);
        output.push(((value >> 16) & 0xff) as u8);
        if !c_padding {
            output.push(((value >> 8) & 0xff) as u8);
        }
        if !d_padding {
            output.push((value & 0xff) as u8);
        }
        if output.len() > MAX_DECODED_IMAGE_BYTES {
            return Err(ProviderError::Api(
                "image output exceeds the size limit".into(),
            ));
        }
    }
    Ok(output)
}

fn base64_value(byte: u8) -> Result<u8, ProviderError> {
    match byte {
        b'A'..=b'Z' => Ok(byte - b'A'),
        b'a'..=b'z' => Ok(byte - b'a' + 26),
        b'0'..=b'9' => Ok(byte - b'0' + 52),
        b'+' => Ok(62),
        b'/' => Ok(63),
        _ => Err(ProviderError::Api(
            "image output encoding is invalid".into(),
        )),
    }
}

#[derive(Deserialize)]
struct ImageResponse {
    data: Vec<ImageResponseItem>,
}

#[derive(Deserialize)]
struct ImageResponseItem {
    #[serde(default)]
    b64_json: Option<String>,
    #[serde(default)]
    media_type: Option<String>,
}
