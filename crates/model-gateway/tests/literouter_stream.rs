use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use evohime_model_gateway::config::{LiteRouterConfig, RequestPacingConfig};
use evohime_model_gateway::providers::literouter::LiteRouterProvider;
use evohime_model_gateway::providers::{ChatMessage, ChatRole, ModelProvider};
use evohime_model_gateway::{ChatStreamItem, LlmUsage, RetryPolicy};
use futures_util::StreamExt;

fn push_delta(output: &mut String, item: ChatStreamItem) {
    if let ChatStreamItem::Delta(text) = item {
        output.push_str(&text);
    }
}

#[tokio::test]
async fn literouter_streams_sse_chunks() {
    let server = MockServer::start().await;
    let sse_body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"!\"}}]}\n\n",
        "data: [DONE]\n\n",
    );

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(sse_body)
                .insert_header("content-type", "text/event-stream"),
        )
        .mount(&server)
        .await;

    let provider = LiteRouterProvider::new(LiteRouterConfig {
        api_key: "lr_test".to_string(),
        base_url: format!("{}/v1", server.uri()),
        model: "test-paid-model".to_string(),
    })
    .expect("provider");

    let mut stream = provider.stream_chat(&[ChatMessage::text(ChatRole::User, "hi")]);

    let mut output = String::new();
    while let Some(chunk) = stream.next().await {
        push_delta(&mut output, chunk.expect("chunk"));
    }

    assert_eq!(output, "Hello!");
}

#[tokio::test]
async fn literouter_streams_usage_chunk() {
    let server = MockServer::start().await;
    let sse_body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":1,\"total_tokens\":4}}\n\n",
        "data: [DONE]\n\n",
    );

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(sse_body)
                .insert_header("content-type", "text/event-stream"),
        )
        .mount(&server)
        .await;

    let provider = LiteRouterProvider::new(LiteRouterConfig {
        api_key: "lr_test".to_string(),
        base_url: format!("{}/v1", server.uri()),
        model: "test-paid-model".to_string(),
    })
    .expect("provider");

    let mut stream = provider.stream_chat(&[ChatMessage::text(ChatRole::User, "hi")]);

    let mut output = String::new();
    let mut usage = None;
    while let Some(chunk) = stream.next().await {
        match chunk.expect("chunk") {
            ChatStreamItem::Delta(text) => output.push_str(&text),
            ChatStreamItem::Thinking(_) => {}
            ChatStreamItem::Usage(value) => usage = Some(value),
        }
    }

    assert_eq!(output, "Hi");
    assert_eq!(
        usage,
        Some(LlmUsage {
            prompt_tokens: 3,
            completion_tokens: 1,
            total_tokens: 4,
            ..Default::default()
        })
    );
}

#[tokio::test]
async fn literouter_retries_after_429_then_streams() {
    let server = MockServer::start().await;
    let sse_body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
        "data: [DONE]\n\n",
    );

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "0")
                .set_body_string("slow down"),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(sse_body)
                .insert_header("content-type", "text/event-stream"),
        )
        .mount(&server)
        .await;

    let provider = LiteRouterProvider::with_retry(
        LiteRouterConfig {
            api_key: "lr_test".to_string(),
            base_url: format!("{}/v1", server.uri()),
            model: "test-paid-model".to_string(),
        },
        RetryPolicy::for_tests(2),
    )
    .expect("provider");

    let mut stream = provider.stream_chat(&[ChatMessage::text(ChatRole::User, "hi")]);

    let mut output = String::new();
    while let Some(chunk) = stream.next().await {
        push_delta(&mut output, chunk.expect("chunk"));
    }
    assert_eq!(output, "ok");
}

#[tokio::test]
async fn literouter_does_not_retry_client_errors() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(400).set_body_string("bad request"))
        .expect(1)
        .mount(&server)
        .await;

    let provider = LiteRouterProvider::with_retry(
        LiteRouterConfig {
            api_key: "lr_test".to_string(),
            base_url: format!("{}/v1", server.uri()),
            model: "test-paid-model".to_string(),
        },
        RetryPolicy::for_tests(3),
    )
    .expect("provider");

    let mut stream = provider.stream_chat(&[ChatMessage::text(ChatRole::User, "hi")]);

    let err = stream
        .next()
        .await
        .expect("error item")
        .expect_err("should fail");
    assert!(err.to_string().contains("400"));
    assert!(!err.to_string().contains("bad request"));
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn literouter_quota_error_does_not_include_provider_body() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(429).set_body_string(
            "quota exceeded: https://provider.test/quota?token=secret-provider-body",
        ))
        .mount(&server)
        .await;

    let provider = LiteRouterProvider::with_retry(
        LiteRouterConfig {
            api_key: "lr_test".to_string(),
            base_url: format!("{}/v1", server.uri()),
            model: "test-paid-model".to_string(),
        },
        RetryPolicy::none(),
    )
    .expect("provider");

    let mut stream = provider.stream_chat(&[ChatMessage::text(ChatRole::User, "hi")]);
    let err = stream
        .next()
        .await
        .expect("error item")
        .expect_err("quota failure should be returned");

    assert!(err.to_string().contains("quota exhausted"));
    assert!(!err.to_string().contains("provider.test"));
    assert!(!err.to_string().contains("secret-provider-body"));
}

#[tokio::test]
async fn literouter_retries_tier_rate_limit_403_then_streams() {
    let server = MockServer::start().await;
    let sse_body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
        "data: [DONE]\n\n",
    );

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(403).set_body_string(
            "[LiteRouter] Rate limit exceeded for your tier (0 seconds between messages). \
             You can upgrade your tier to reduce the cooldown period.",
        ))
        .up_to_n_times(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(sse_body)
                .insert_header("content-type", "text/event-stream"),
        )
        .mount(&server)
        .await;

    let provider = LiteRouterProvider::with_retry(
        LiteRouterConfig {
            api_key: "lr_test".to_string(),
            base_url: format!("{}/v1", server.uri()),
            model: "test-paid-model".to_string(),
        },
        RetryPolicy::for_tests(2),
    )
    .expect("provider");

    let mut stream = provider.stream_chat(&[ChatMessage::text(ChatRole::User, "hi")]);

    let mut output = String::new();
    while let Some(chunk) = stream.next().await {
        push_delta(&mut output, chunk.expect("chunk"));
    }
    assert_eq!(output, "ok");
}

#[tokio::test]
async fn literouter_rate_limit_error_keeps_rate_limit_classification() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(403).set_body_string(
            "[LiteRouter] Rate limit exceeded for your tier (7 seconds between messages).",
        ))
        .mount(&server)
        .await;

    let provider = LiteRouterProvider::with_retry(
        LiteRouterConfig {
            api_key: "lr_test".to_string(),
            base_url: format!("{}/v1", server.uri()),
            model: "test-paid-model".to_string(),
        },
        RetryPolicy::none(),
    )
    .expect("provider");

    let mut stream = provider.stream_chat(&[ChatMessage::text(ChatRole::User, "hi")]);
    let err = stream
        .next()
        .await
        .expect("error item")
        .expect_err("rate limit failure should be returned");

    let message = err.to_string();
    assert!(message.contains("rate limit"), "{message}");
    assert!(!message.contains("quota exhausted"), "{message}");
    assert!(!message.contains("provider.test"), "{message}");
}

#[tokio::test]
async fn literouter_403_concurrency_limit_retries_the_same_model() {
    let server = MockServer::start().await;
    let model = "test-concurrency-retry-model";
    let sse_body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
        "data: [DONE]\n\n",
    );
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(serde_json::json!({ "model": model })))
        .respond_with(ResponseTemplate::new(403).set_body_string("Too many concurrent requests"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(serde_json::json!({ "model": model })))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(sse_body)
                .insert_header("content-type", "text/event-stream"),
        )
        .expect(1)
        .mount(&server)
        .await;

    let provider = LiteRouterProvider::with_retry(
        LiteRouterConfig {
            api_key: "lr_test".to_string(),
            base_url: format!("{}/v1", server.uri()),
            model: model.to_string(),
        },
        RetryPolicy::for_tests(2),
    )
    .expect("provider");
    let mut stream = provider.stream_chat(&[ChatMessage::text(ChatRole::User, "hi")]);
    let mut output = String::new();
    while let Some(chunk) = stream.next().await {
        push_delta(&mut output, chunk.expect("chunk"));
    }
    assert_eq!(output, "ok");
    evohime_model_gateway::clear_rate_limit(model);
}

#[tokio::test]
async fn literouter_403_concurrency_error_reports_safe_rate_limit_diagnostics() {
    let server = MockServer::start().await;
    let model = "test-concurrency-diagnostics-model";
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(403)
                .set_body_string("Too many concurrent requests from this API key"),
        )
        .expect(1)
        .mount(&server)
        .await;

    let provider = LiteRouterProvider::with_retry(
        LiteRouterConfig {
            api_key: "lr_test".to_string(),
            base_url: format!("{}/v1", server.uri()),
            model: model.to_string(),
        },
        RetryPolicy::none(),
    )
    .expect("provider");
    let mut stream = provider.stream_chat(&[ChatMessage::text(ChatRole::User, "hi")]);
    let error = stream
        .next()
        .await
        .expect("error item")
        .expect_err("concurrency limit should be returned as a rate limit");

    assert_eq!(error.failure_code(), "provider_rate_limited");
    assert_eq!(error.http_status(), Some(403));
    let diagnostics = error.diagnostics().expect("structured diagnostics");
    assert_eq!(diagnostics.error_type.as_deref(), Some("rate_limit_error"));
    assert_eq!(diagnostics.code.as_deref(), Some("concurrency_limit"));
    assert_eq!(diagnostics.message.as_deref(), Some("rate limit exceeded"));
    assert_eq!(diagnostics.provider_attempts, 1);
    assert!(!error.to_string().contains("auth"));
    assert!(!error.to_string().contains("Too many concurrent"));
    evohime_model_gateway::clear_rate_limit(model);
}

#[tokio::test]
async fn literouter_shares_concurrency_queue_across_adapters() {
    let server = MockServer::start().await;
    let model = "test-shared-queue-model";
    let arrivals = Arc::new(Mutex::new(Vec::<Instant>::new()));
    let recorded = Arc::clone(&arrivals);
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(move |_req: &wiremock::Request| {
            if let Ok(mut times) = recorded.lock() {
                times.push(Instant::now());
            }
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({
                    "choices": [{ "message": { "content": "ok" } }]
                }))
                .set_delay(Duration::from_millis(120))
        })
        .expect(2)
        .mount(&server)
        .await;

    let config = LiteRouterConfig {
        api_key: "shared-queue-key".to_string(),
        base_url: format!("{}/v1", server.uri()),
        model: model.to_string(),
    };
    let first_provider = LiteRouterProvider::with_pacing(
        config.clone(),
        RetryPolicy::default(),
        RequestPacingConfig::disabled(),
    )
    .expect("provider");
    let second_provider = LiteRouterProvider::with_pacing(
        config,
        RetryPolicy::default(),
        RequestPacingConfig::disabled(),
    )
    .expect("provider");
    let messages = [ChatMessage::text(ChatRole::User, "hi")];
    let (first, second) = tokio::join!(
        first_provider.chat_with_tools(Some(model), &messages, &[]),
        second_provider.chat_with_tools(Some(model), &messages, &[])
    );
    assert_eq!(first.expect("first").content, "ok");
    assert_eq!(second.expect("second").content, "ok");
    let arrivals = arrivals.lock().expect("arrivals");
    assert_eq!(arrivals.len(), 2);
    let gap = arrivals[1].saturating_duration_since(arrivals[0]);
    assert!(
        gap >= Duration::from_millis(80),
        "shared queue must keep only one in-flight request per credential, gap was {gap:?}"
    );
}

#[tokio::test]
async fn literouter_sends_evohime_identity_headers() {
    use wiremock::matchers::header;

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header(
            "user-agent",
            evohime_model_gateway::CLIENT_USER_AGENT,
        ))
        .and(header("x-title", evohime_model_gateway::CLIENT_X_TITLE))
        .and(header(
            "x-openrouter-title",
            evohime_model_gateway::CLIENT_X_OPENROUTER_TITLE,
        ))
        .and(header(
            "http-referer",
            evohime_model_gateway::CLIENT_HTTP_REFERER,
        ))
        .and(header(
            "referer",
            evohime_model_gateway::CLIENT_HTTP_REFERER,
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("data: [DONE]\n\n")
                .insert_header("content-type", "text/event-stream"),
        )
        .expect(1)
        .mount(&server)
        .await;

    let provider = LiteRouterProvider::with_retry(
        LiteRouterConfig {
            api_key: "lr_test".to_string(),
            base_url: format!("{}/v1", server.uri()),
            model: "test-paid-model".to_string(),
        },
        RetryPolicy::none(),
    )
    .expect("provider");

    let mut stream = provider.stream_chat(&[ChatMessage::text(ChatRole::User, "hi")]);
    while let Some(item) = stream.next().await {
        item.expect("stream item");
    }
}
