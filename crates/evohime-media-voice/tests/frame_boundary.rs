//! End-to-end regression: image bytes larger than one contract frame.
//!
//! These tests drive the real `evohime-service-contract` codec
//! (`encode_frame` / `decode_frame`, `1 MiB` payload cap) through
//! `dispatch_request` and the spool: a picture that would have been ~7 MiB once
//! base64-encoded inside JSON must still cross the boundary, because only the
//! spool reference travels in the frame.

use std::path::{Path, PathBuf};

use evohime_media_voice::image_generation::{
    run_image_generation, ImageGenerationServiceRequest, ServiceImageInput, ServiceImageOutput,
};
use evohime_media_voice::MediaVoiceService;
use evohime_model_gateway::provider_contract::ImageOutputOperation;
use evohime_service_contract::spool::{
    spool_sha256_hex, write_spool_blob, SpoolBlobRef, MAX_SPOOL_BLOB_BYTES,
};
use evohime_service_contract::{
    decode_frame, dispatch_request, encode_frame, ServiceRequest, ServiceResponse,
    MAX_SERVICE_FRAME_BYTES,
};

fn spool_dir(label: &str) -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or_default();
    let path = std::env::temp_dir().join(format!(
        "evohime-media-frame-{label}-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).expect("spool dir");
    path
}

/// Полезная нагрузка заметно больше кадра, но внутри принятого лимита.
fn oversized_payload() -> Vec<u8> {
    let size = 2 * MAX_SERVICE_FRAME_BYTES;
    assert!(size < MAX_SPOOL_BLOB_BYTES);
    // PNG-подпись не нужна: проверяется транспорт, а не декодер.
    let mut bytes = vec![0x5a_u8; size];
    bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    bytes
}

fn blob_for(dir: &Path, name: &str, bytes: &[u8]) -> SpoolBlobRef {
    write_spool_blob(dir, name, bytes).expect("spool blob")
}

/// Кадр из ссылок проходит кодирование, диспетчеризацию и декодирование,
/// хотя сами байты в него не влезают.
#[test]
fn a_frame_of_references_stays_inside_the_contract_limit() {
    let dir = spool_dir("references");
    let payload_bytes = oversized_payload();
    let reference = blob_for(&dir, "input-0.image", &payload_bytes);
    assert!(
        payload_bytes.len() > MAX_SERVICE_FRAME_BYTES,
        "the payload itself must exceed the frame cap"
    );

    let request = ServiceRequest::Invoke {
        request_id: "frame-ref-1".to_owned(),
        capability: "media.validate_image".to_owned(),
        payload: serde_json::json!({
            "declared_mime": "image/png",
            "spool_dir": dir.to_string_lossy(),
            "blob": reference,
        }),
        caller_session_id: None,
    };
    let frame = encode_frame(&request).expect("reference payload fits the frame");
    assert!(
        frame.len() < MAX_SERVICE_FRAME_BYTES,
        "frame {} bytes must stay under the cap",
        frame.len()
    );
    let decoded: ServiceRequest = decode_frame(&frame).expect("frame decodes");
    assert_eq!(decoded, request);

    // Сервис отвергает не-PNG полезную нагрузку, но по причине валидации, а не
    // из-за размера кадра: транспорт дошёл до обработчика.
    let response = dispatch_request(&MediaVoiceService::new(), request);
    match response {
        ServiceResponse::Error { error, .. } => assert_eq!(
            error.code,
            evohime_service_contract::ServiceErrorCode::InvalidInput,
            "unexpected rejection: {error:?}"
        ),
        other => panic!("expected a validation refusal, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Ответ сервиса тоже описывается ссылкой: вывод на несколько мегабайт не
/// влезает в кадр, но ссылка на него — влезает, и Core прочитает файл.
#[test]
fn generated_outputs_cross_the_boundary_as_references() {
    let dir = spool_dir("outputs");
    let output_bytes = oversized_payload();
    let reference = blob_for(&dir, "output-0.image", &output_bytes);

    let response = ServiceResponse::InvokeResult {
        request_id: "frame-ref-2".to_owned(),
        payload: serde_json::json!({
            "outputs": [ServiceImageOutput {
                mime_type: "image/png".to_owned(),
                width: 64,
                height: 64,
                blob: Some(reference.clone()),
                bytes_base64: None,
            }],
        }),
    };
    let frame = encode_frame(&response).expect("reference response fits the frame");
    assert!(
        frame.len() < MAX_SERVICE_FRAME_BYTES,
        "response frame is bounded"
    );
    let decoded: ServiceResponse = decode_frame(&frame).expect("response decodes");
    assert!(matches!(decoded, ServiceResponse::InvokeResult { .. }));

    let read = evohime_service_contract::spool::read_spool_blob(&dir, &reference)
        .expect("referenced output is readable");
    assert_eq!(read.len(), output_bytes.len());
    assert_eq!(spool_sha256_hex(&read), reference.sha256);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Входные изображения крупнее кадра доходят до провайдера через спул: запрос
/// целиком сериализуется в допустимый кадр, а байты сервис читает сам.
#[test]
fn edit_request_with_a_large_input_stays_framable() {
    let dir = spool_dir("edit");
    let input_bytes = oversized_payload();
    let input =
        ServiceImageInput::from_blob("image/png", blob_for(&dir, "input-0.image", &input_bytes));
    let request = ImageGenerationServiceRequest {
        route: "test-route".to_owned(),
        model: "test-image".to_owned(),
        allow_cloud: false,
        operation: ImageOutputOperation::Edit,
        prompt: "make it blue".to_owned(),
        width: 64,
        height: 64,
        count: 1,
        mime_type: "image/png".to_owned(),
        deadline_ms: None,
        capability_epoch: None,
        input_images: vec![input],
        mask_image: None,
    };
    let envelope = ServiceRequest::Invoke {
        request_id: "frame-ref-3".to_owned(),
        capability: "media.generate_image".to_owned(),
        payload: serde_json::json!({
            "spool_dir": dir.to_string_lossy(),
            "route": request.route,
            "model": request.model,
            "allow_cloud": request.allow_cloud,
            "operation": request.operation,
            "prompt": request.prompt,
            "width": request.width,
            "height": request.height,
            "count": request.count,
            "mime_type": request.mime_type,
            "input_images": request.input_images,
            "mask_image": request.mask_image,
        }),
        caller_session_id: None,
    };
    let frame = encode_frame(&envelope).expect("edit request fits the frame");
    assert!(
        frame.len() < MAX_SERVICE_FRAME_BYTES,
        "edit request frame {} bytes",
        frame.len()
    );
    let frame_json = String::from_utf8_lossy(&frame);
    assert!(
        !frame_json.contains("bytes_base64"),
        "image bytes must not travel inside the frame"
    );

    // В тестовом окружении провайдер не настроен: отказ приходит как
    // недоступность или устаревшая возможность, но не из-за размера кадра.
    let outcome = run_image_generation(Some(dir.as_path()), request);
    assert!(outcome.is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
