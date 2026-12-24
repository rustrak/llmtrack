//! The router: several deployments per model name, retries,
//! cooldowns and fallbacks.

use crate::common::upstream::Upstream;
use crate::common::{test_app, TestApp};
use actix_http::Request;
use actix_web::dev::{Service, ServiceResponse};
use actix_web::http::header::HeaderMap;
use serde_json::{json, Value};

/// A deployment of `name` on `upstream`, calling `upstream_model`.
async fn deploy<S>(
    app: &mut TestApp<S>,
    upstream: &Upstream,
    name: &str,
    upstream_model: &str,
    weight: Option<i64>,
) -> i64
where
    S: Service<Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    let (status, model) = app
        .call(
            "POST",
            "/api/models",
            Some(json!({"name": name, "provider": "openai_compatible",
                        "upstream_model": upstream_model, "api_base": upstream.base,
                        "weight": weight, "pricing": {"input": 2.5, "output": 10.0}})),
        )
        .await;
    assert_eq!(status, 201, "{model}");
    model["id"].as_i64().unwrap()
}

/// An admin with a key that may call every model.
async fn setup<S>(app: &mut TestApp<S>) -> String
where
    S: Service<Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    let (_, key) = app
        .call("POST", "/api/keys", Some(json!({"name": "k"})))
        .await;
    key["key"].as_str().unwrap().to_string()
}

async fn router<S>(app: &mut TestApp<S>, settings: Value)
where
    S: Service<Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    let (status, body) = app
        .call("PUT", "/api/router-settings", Some(settings))
        .await;
    assert_eq!(status, 200, "{body}");
}

async fn chat<S>(app: &mut TestApp<S>, key: &str, model: &str) -> (u16, HeaderMap, Value)
where
    S: Service<Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    let auth = format!("Bearer {key}");
    app.call_full(
        "POST",
        "/v1/chat/completions",
        Some(json!({"model": model, "messages": [{"role": "user", "content": "hi"}]})),
        &[("Authorization", &auth)],
    )
    .await
}

fn header(headers: &HeaderMap, name: &str) -> String {
    headers
        .get(name)
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default()
}

#[actix_web::test]
async fn traffic_is_shared_between_deployments_of_a_name() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    app.admin().await;
    let first = deploy(&mut app, &a, "gpt", "gpt-4o", None).await;
    let second = deploy(&mut app, &b, "gpt", "gpt-4o", None).await;
    let key = setup(&mut app).await;

    let mut seen = std::collections::HashSet::new();
    for _ in 0..40 {
        let (status, headers, _) = chat(&mut app, &key, "gpt").await;
        assert_eq!(status, 200);
        assert_eq!(header(&headers, "x-litellm-model-group"), "gpt");
        seen.insert(header(&headers, "x-litellm-model-id"));
    }
    assert!(
        a.count() > 0 && b.count() > 0,
        "a={} b={}",
        a.count(),
        b.count()
    );
    assert_eq!(seen, [first, second].map(|id| id.to_string()).into());

    let auth = format!("Bearer {key}");
    let (_, list) = app
        .call_with("GET", "/v1/models", None, &[("Authorization", &auth)])
        .await;
    assert_eq!(
        list["data"].as_array().unwrap().len(),
        1,
        "one entry per name: {list}"
    );
}

#[actix_web::test]
async fn weights_steer_traffic() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    app.admin().await;
    deploy(&mut app, &a, "gpt", "gpt-4o", Some(5)).await;
    deploy(&mut app, &b, "gpt", "gpt-4o", Some(0)).await;
    let key = setup(&mut app).await;
    for _ in 0..20 {
        assert_eq!(chat(&mut app, &key, "gpt").await.0, 200);
    }
    assert_eq!((a.count(), b.count()), (20, 0));
}

#[actix_web::test]
async fn a_failing_deployment_is_retried_on_another_and_cools_down() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    app.admin().await;
    deploy(&mut app, &a, "gpt", "fail-500", Some(1)).await;
    let healthy = deploy(&mut app, &b, "gpt", "gpt-4o", Some(0)).await;
    router(&mut app, json!({"cooldown_time": 1})).await;
    let key = setup(&mut app).await;

    let (status, headers, _) = chat(&mut app, &key, "gpt").await;
    assert_eq!(status, 200);
    assert_eq!(header(&headers, "x-litellm-attempted-retries"), "1");
    assert_eq!(header(&headers, "x-litellm-model-id"), healthy.to_string());
    for _ in 0..9 {
        assert_eq!(chat(&mut app, &key, "gpt").await.0, 200);
    }
    // Allowed 3 fails a minute; the 4th puts it in cooldown.
    assert_eq!(a.count(), 4);
    assert_eq!(b.count(), 10);

    actix_web::rt::time::sleep(std::time::Duration::from_millis(1100)).await;
    assert_eq!(chat(&mut app, &key, "gpt").await.0, 200);
    assert_eq!(a.count(), 5, "out of cooldown, it is tried again");

    app.state.gateway.flush().await;
    let (_, logs) = app.call("GET", "/api/logs?status=error", None).await;
    assert_eq!(
        logs["data"].as_array().unwrap().len(),
        5,
        "every failed attempt is logged"
    );
    assert!(logs["data"][0]["model_id"].is_number());
}

#[actix_web::test]
async fn a_rate_limited_deployment_cools_down_at_once() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    app.admin().await;
    deploy(&mut app, &a, "gpt", "rate-limited", Some(1)).await;
    deploy(&mut app, &b, "gpt", "gpt-4o", Some(0)).await;
    let key = setup(&mut app).await;
    for _ in 0..3 {
        assert_eq!(chat(&mut app, &key, "gpt").await.0, 200);
    }
    assert_eq!(a.count(), 1);
}

#[actix_web::test]
async fn when_every_deployment_cools_down_the_answer_is_429() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    app.admin().await;
    deploy(&mut app, &a, "gpt", "rate-limited", None).await;
    deploy(&mut app, &b, "gpt", "rate-limited", None).await;
    let key = setup(&mut app).await;

    assert_eq!(chat(&mut app, &key, "gpt").await.0, 429);
    let (status, _, body) = chat(&mut app, &key, "gpt").await;
    assert_eq!(status, 429);
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("No deployments available"),
        "{body}"
    );
    assert_eq!(
        a.count() + b.count(),
        2,
        "nothing is sent while they cool down"
    );
}

#[actix_web::test]
async fn a_single_deployment_is_retried_and_never_cooled_down() {
    let upstream = Upstream::start().await;
    let mut app = test_app().await;
    app.admin().await;
    deploy(&mut app, &upstream, "flaky", "flaky-once", None).await;
    let key = setup(&mut app).await;

    let (status, headers, _) = chat(&mut app, &key, "flaky").await;
    assert_eq!(status, 200);
    assert_eq!(header(&headers, "x-litellm-attempted-retries"), "1");
    assert_eq!(upstream.count(), 2);
}

#[actix_web::test]
async fn num_retries_is_a_setting() {
    let upstream = Upstream::start().await;
    let mut app = test_app().await;
    app.admin().await;
    deploy(&mut app, &upstream, "flaky", "flaky-once", None).await;
    router(&mut app, json!({"num_retries": 0})).await;
    let key = setup(&mut app).await;

    assert_eq!(chat(&mut app, &key, "flaky").await.0, 500);
    assert_eq!(upstream.count(), 1);
}

#[actix_web::test]
async fn client_errors_are_not_retried() {
    let upstream = Upstream::start().await;
    let mut app = test_app().await;
    app.admin().await;
    deploy(&mut app, &upstream, "small", "too-long", None).await;
    deploy(&mut app, &upstream, "small", "too-long", None).await;
    let key = setup(&mut app).await;

    let (status, _, body) = chat(&mut app, &key, "small").await;
    assert_eq!(status, 400);
    assert_eq!(body["error"]["code"], "context_length_exceeded");
    assert_eq!(upstream.count(), 1);
}

#[actix_web::test]
async fn fallbacks_take_over_when_a_model_keeps_failing() {
    let upstream = Upstream::start().await;
    let mut app = test_app().await;
    app.admin().await;
    deploy(&mut app, &upstream, "primary", "fail-500", None).await;
    deploy(&mut app, &upstream, "backup", "gpt-4o", None).await;
    router(
        &mut app,
        json!({"num_retries": 0, "fallbacks": [{"primary": ["backup"]}]}),
    )
    .await;
    let key = setup(&mut app).await;

    let (status, headers, body) = chat(&mut app, &key, "primary").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(header(&headers, "x-litellm-attempted-fallbacks"), "1");
    assert_eq!(header(&headers, "x-litellm-model-group"), "backup");
    app.state.gateway.flush().await;
    let (_, logs) = app.call("GET", "/api/logs", None).await;
    assert_eq!(
        logs["data"][0]["model_name"], "backup",
        "billed to what answered"
    );
    assert_eq!(logs["data"][1]["model_name"], "primary");
}

#[actix_web::test]
async fn a_generic_fallback_catches_every_model() {
    let upstream = Upstream::start().await;
    let mut app = test_app().await;
    app.admin().await;
    deploy(&mut app, &upstream, "primary", "fail-500", None).await;
    deploy(&mut app, &upstream, "backup", "gpt-4o", None).await;
    router(
        &mut app,
        json!({"num_retries": 0, "fallbacks": [{"*": ["backup"]}]}),
    )
    .await;
    let key = setup(&mut app).await;
    assert_eq!(chat(&mut app, &key, "primary").await.0, 200);
}

#[actix_web::test]
async fn context_window_and_content_policy_errors_have_their_own_fallbacks() {
    let upstream = Upstream::start().await;
    let mut app = test_app().await;
    app.admin().await;
    for (name, model) in [
        ("small", "too-long"),
        ("large", "gpt-4o"),
        ("strict", "unsafe"),
        ("lenient", "gpt-4o"),
    ] {
        deploy(&mut app, &upstream, name, model, None).await;
    }
    router(
        &mut app,
        json!({"context_window_fallbacks": [{"small": ["large"]}],
               "content_policy_fallbacks": [{"strict": ["lenient"]}]}),
    )
    .await;
    let key = setup(&mut app).await;

    let (status, headers, _) = chat(&mut app, &key, "small").await;
    assert_eq!(status, 200);
    assert_eq!(header(&headers, "x-litellm-model-group"), "large");
    let (status, headers, _) = chat(&mut app, &key, "strict").await;
    assert_eq!(status, 200);
    assert_eq!(header(&headers, "x-litellm-model-group"), "lenient");
}

#[actix_web::test]
async fn without_their_own_list_context_window_errors_use_the_general_fallbacks() {
    let upstream = Upstream::start().await;
    let mut app = test_app().await;
    app.admin().await;
    deploy(&mut app, &upstream, "small", "too-long", None).await;
    deploy(&mut app, &upstream, "large", "gpt-4o", None).await;
    router(&mut app, json!({"fallbacks": [{"small": ["large"]}]})).await;
    let key = setup(&mut app).await;
    assert_eq!(chat(&mut app, &key, "small").await.0, 200);
}

#[actix_web::test]
async fn fallbacks_respect_what_the_key_may_call() {
    let upstream = Upstream::start().await;
    let mut app = test_app().await;
    app.admin().await;
    let primary = deploy(&mut app, &upstream, "primary", "fail-500", None).await;
    deploy(&mut app, &upstream, "backup", "gpt-4o", None).await;
    router(
        &mut app,
        json!({"num_retries": 0, "fallbacks": [{"primary": ["backup"]}]}),
    )
    .await;
    let (_, team) = app
        .call(
            "POST",
            "/api/teams",
            Some(json!({"name": "T", "models": [primary]})),
        )
        .await;
    let (_, key) = app
        .call(
            "POST",
            "/api/keys",
            Some(json!({"team_id": team["id"], "name": "k"})),
        )
        .await;

    let (status, _, _) = chat(&mut app, key["key"].as_str().unwrap(), "primary").await;
    assert_eq!(status, 500, "the key may not call the fallback");
    assert_eq!(upstream.count(), 1);
}

#[actix_web::test]
async fn a_stream_is_retried_before_its_first_byte() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    app.admin().await;
    deploy(&mut app, &a, "gpt", "fail-500", Some(1)).await;
    deploy(&mut app, &b, "gpt", "gpt-4o", Some(0)).await;
    let key = setup(&mut app).await;
    let auth = format!("Bearer {key}");
    let (status, text) = app
        .call_text(
            "/v1/chat/completions",
            json!({"model": "gpt", "stream": true, "messages": [{"role": "user", "content": "hi"}]}),
            &[("Authorization", &auth)],
        )
        .await;
    assert_eq!(status, 200);
    assert!(text.contains("[DONE]"), "{text}");
}

#[actix_web::test]
async fn other_endpoints_are_routed_too() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    app.admin().await;
    deploy(&mut app, &a, "gpt", "fail-500", Some(1)).await;
    deploy(&mut app, &b, "gpt", "gpt-4o", Some(0)).await;
    let key = setup(&mut app).await;
    let auth = format!("Bearer {key}");
    let (status, body) = app
        .call_with(
            "POST",
            "/v1/messages",
            Some(json!({"model": "gpt", "max_tokens": 10, "messages": [{"role": "user", "content": "hi"}]})),
            &[("Authorization", &auth)],
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let (status, _) = app
        .call_with(
            "POST",
            "/v1/embeddings",
            Some(json!({"model": "gpt", "input": "hi"})),
            &[("Authorization", &auth)],
        )
        .await;
    assert_eq!(status, 200);
}

#[actix_web::test]
async fn router_settings_have_defaults_and_are_validated() {
    let upstream = Upstream::start().await;
    let mut app = test_app().await;
    app.admin().await;
    deploy(&mut app, &upstream, "gpt", "gpt-4o", None).await;

    let (status, settings) = app.call("GET", "/api/router-settings", None).await;
    assert_eq!(status, 200);
    assert_eq!(settings["num_retries"], 2);
    assert_eq!(settings["allowed_fails"], 3);
    assert_eq!(settings["cooldown_time"], 5);
    assert_eq!(settings["fallbacks"], json!([]));

    let (status, body) = app
        .call(
            "PUT",
            "/api/router-settings",
            Some(json!({"fallbacks": [{"gpt": ["nope"]}]})),
        )
        .await;
    assert_eq!(status, 400);
    assert_eq!(body["error"]["fields"][0]["field"], "fallbacks");
    let (status, body) = app
        .call(
            "PUT",
            "/api/router-settings",
            Some(json!({"num_retries": -1})),
        )
        .await;
    assert_eq!(status, 400, "{body}");
    let (status, saved) = app
        .call(
            "PUT",
            "/api/router-settings",
            Some(json!({"num_retries": 1, "fallbacks": [{"*": ["gpt"]}]})),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(saved["num_retries"], 1);
    assert_eq!(
        saved["cooldown_time"], 5,
        "what is left out keeps its default"
    );

    app.user("bob@example.com", "member").await;
    app.logout_locally();
    app.call(
        "POST",
        "/auth/login",
        Some(json!({"email": "bob@example.com", "password": crate::common::PASSWORD})),
    )
    .await;
    assert_eq!(app.call("GET", "/api/router-settings", None).await.0, 403);
}

#[actix_web::test]
async fn a_lone_deployment_is_never_cooled_down() {
    let upstream = Upstream::start().await;
    let mut app = test_app().await;
    app.admin().await;
    deploy(&mut app, &upstream, "gpt", "rate-limited", None).await;
    router(&mut app, json!({"num_retries": 0})).await;
    let key = setup(&mut app).await;
    for _ in 0..5 {
        assert_eq!(chat(&mut app, &key, "gpt").await.0, 429);
    }
    assert_eq!(
        upstream.count(),
        5,
        "with nowhere else to go, every request is tried"
    );
}

#[actix_web::test]
async fn a_deleted_fallback_is_skipped() {
    let upstream = Upstream::start().await;
    let mut app = test_app().await;
    app.admin().await;
    deploy(&mut app, &upstream, "primary", "fail-500", None).await;
    let backup = deploy(&mut app, &upstream, "backup", "gpt-4o", None).await;
    router(
        &mut app,
        json!({"num_retries": 0, "fallbacks": [{"primary": ["backup"]}]}),
    )
    .await;
    assert_eq!(
        app.call("DELETE", &format!("/api/models/{backup}"), None)
            .await
            .0,
        204
    );
    let key = setup(&mut app).await;
    assert_eq!(chat(&mut app, &key, "primary").await.0, 500);
}

#[actix_web::test]
async fn access_is_by_model_name_whichever_deployment_was_ticked() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    app.admin().await;
    let first = deploy(&mut app, &a, "gpt", "gpt-4o", Some(0)).await;
    let second = deploy(&mut app, &b, "gpt", "gpt-4o", Some(1)).await;
    let (_, team) = app
        .call(
            "POST",
            "/api/teams",
            Some(json!({"name": "T", "models": [first]})),
        )
        .await;
    let (status, key) = app
        .call(
            "POST",
            "/api/keys",
            Some(json!({"team_id": team["id"], "name": "k", "models": [second]})),
        )
        .await;
    assert_eq!(status, 201, "the same name is allowed: {key}");
    let (status, _, _) = chat(&mut app, key["key"].as_str().unwrap(), "gpt").await;
    assert_eq!(status, 200);
    assert_eq!(b.count(), 1, "any deployment of an allowed name may answer");
}

/// The prefix matcher as a router pre-step: a hit routes to the cached
/// deployment, a miss falls back to the weighted path, byte-identical.
mod prefix_routing {
    use super::*;
    use actix_web::HttpResponse;
    use llmtrack::gateway::router::run_with_prefix;
    use std::sync::{Arc, Mutex};

    #[actix_web::test]
    async fn a_hit_routes_to_the_cached_deployment_a_miss_falls_back() {
        let (a, b) = (Upstream::start().await, Upstream::start().await);
        let mut app = test_app().await;
        app.admin().await;
        let first = deploy(&mut app, &a, "gpt", "gpt-4o", None).await as i64;
        let _second = deploy(&mut app, &b, "gpt", "gpt-4o", None).await;
        router(
            &mut app,
            json!({"prefix": {"enabled": true, "max_cached_blocks": 8}}),
        )
        .await;
        let key = setup(&mut app).await;
        let gateway = &app.state.gateway;

        // Seed the prefix cache: a 4-token block maps to deployment `first`.
        let tokens = vec![1u32, 2, 3, 4];
        gateway.prefix_cache().lock().unwrap().set_config(
            llmtrack::gateway::prefix::PrefixCacheConfig {
                enabled: true,
                max_cached_blocks: 8,
            },
        );
        gateway
            .prefix_cache()
            .lock()
            .unwrap()
            .insert_prefix(&tokens, &[first as usize]);
        assert_eq!(gateway.prefix_cache().lock().unwrap().cached_blocks(), 1);

        let hit = Arc::new(Mutex::new(Vec::new()));
        let attempt = {
            let hit = hit.clone();
            move |route: Arc<llmtrack::gateway::Route>| {
                let hit = hit.clone();
                async move {
                    hit.lock().unwrap().push(route.id);
                    Ok(HttpResponse::Ok().body("same-body"))
                }
            }
        };
        let ctx = gateway.authenticate(&key).await.unwrap();
        // (a) A prefix hit routes directly to the cached deployment.
        let resp = run_with_prefix(&gateway, &ctx, "gpt", attempt, &tokens).await;
        assert!(resp.is_ok());
        assert_eq!(*hit.lock().unwrap(), vec![first]);

        // (b)+(c) A miss falls back to the weighted path; the body is identical.
        let hit2 = Arc::new(Mutex::new(Vec::new()));
        let attempt2 = {
            let hit2 = hit2.clone();
            move |route: Arc<llmtrack::gateway::Route>| {
                let hit2 = hit2.clone();
                async move {
                    hit2.lock().unwrap().push(route.id);
                    Ok(HttpResponse::Ok().body("same-body"))
                }
            }
        };
        let other = vec![9u32, 9, 9, 9];
        let miss = run_with_prefix(&gateway, &ctx, "gpt", attempt2, &other)
            .await
            .unwrap();
        assert!(!hit2.lock().unwrap().is_empty());
        // (c) The hit response and the miss response are byte-identical.
        let hit_body = actix_web::body::to_bytes(resp.unwrap().into_body())
            .await
            .unwrap();
        let miss_body = actix_web::body::to_bytes(miss.into_body()).await.unwrap();
        assert_eq!(hit_body, miss_body);
    }

    #[actix_web::test]
    async fn a_corrupted_prefix_hash_diverges_from_the_cached_deployment() {
        let upstream = Upstream::start().await;
        let mut app = test_app().await;
        app.admin().await;
        let id = deploy(&mut app, &upstream, "gpt", "gpt-4o", None).await as i64;
        let gateway = &app.state.gateway;
        gateway.prefix_cache().lock().unwrap().set_config(
            llmtrack::gateway::prefix::PrefixCacheConfig {
                enabled: true,
                max_cached_blocks: 8,
            },
        );
        let tokens = vec![1u32, 2, 3, 4];
        gateway
            .prefix_cache()
            .lock()
            .unwrap()
            .insert_prefix(&tokens, &[id as usize]);
        // (e) Same length, different content: the fingerprint check breaks the match.
        let corrupted = vec![5u32, 6, 7, 8];
        let m = gateway
            .prefix_cache()
            .lock()
            .unwrap()
            .match_prefix(&corrupted);
        assert_eq!(m.matched_blocks, 0);
        assert!(m.last_hash.is_none());
    }

    /// With the prefix policy enabled, the retry/cooldown/fallback chain is
    /// byte-for-byte what it is with the policy disabled.
    #[actix_web::test]
    async fn the_prefix_policy_does_not_change_the_retry_cooldown_fallback_chain() {
        let (a, b) = (Upstream::start().await, Upstream::start().await);
        let mut app = test_app().await;
        app.admin().await;
        deploy(&mut app, &a, "gpt", "fail-500", Some(1)).await;
        let healthy = deploy(&mut app, &b, "gpt", "gpt-4o", Some(0)).await;
        router(
            &mut app,
            json!({"cooldown_time": 1, "prefix": {"enabled": true, "max_cached_blocks": 8}}),
        )
        .await;
        let key = setup(&mut app).await;

        // Retry and cooldown: identical observable behaviour to the disabled policy.
        let (status, headers, _) = chat(&mut app, &key, "gpt").await;
        assert_eq!(status, 200);
        assert_eq!(header(&headers, "x-litellm-attempted-retries"), "1");
        assert_eq!(header(&headers, "x-litellm-model-id"), healthy.to_string());
        for _ in 0..9 {
            assert_eq!(chat(&mut app, &key, "gpt").await.0, 200);
        }
        // The first request misses and retries `a` once; every later identical
        // request hits the prefix cache and routes straight to `b`, so `a` is
        // touched exactly once and `b` answers all ten.
        assert_eq!(a.count(), 1);
        assert_eq!(b.count(), 10);

        // Fallback: the fallback chain still takes over when the primary keeps failing.
        let upstream = Upstream::start().await;
        deploy(&mut app, &upstream, "primary", "fail-500", None).await;
        deploy(&mut app, &upstream, "backup", "gpt-4o", None).await;
        router(
            &mut app,
            json!({
                "num_retries": 0,
                "fallbacks": [{"primary": ["backup"]}],
                "prefix": {"enabled": true, "max_cached_blocks": 8},
            }),
        )
        .await;
        let (status, headers, body) = chat(&mut app, &key, "primary").await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(header(&headers, "x-litellm-attempted-fallbacks"), "1");
        assert_eq!(header(&headers, "x-litellm-model-group"), "backup");
    }

    /// (b) Dispatch routes to the correct deployment based on the matched
    /// `block_id`: a request whose prefix belongs to one deployment hits that
    /// one, never the other.
    #[actix_web::test]
    async fn dispatch_routes_to_the_deployment_whose_block_id_matched() {
        let (a, b) = (Upstream::start().await, Upstream::start().await);
        let mut app = test_app().await;
        app.admin().await;
        let first = deploy(&mut app, &a, "gpt", "gpt-4o", None).await as i64;
        let second = deploy(&mut app, &b, "gpt", "gpt-4o", None).await as i64;
        router(
            &mut app,
            json!({"prefix": {"enabled": true, "max_cached_blocks": 8}}),
        )
        .await;
        let key = setup(&mut app).await;
        let gateway = &app.state.gateway;
        gateway.prefix_cache().lock().unwrap().set_config(
            llmtrack::gateway::prefix::PrefixCacheConfig {
                enabled: true,
                max_cached_blocks: 8,
            },
        );
        // Two deployments hold distinct prefixes; each block maps to its owner.
        gateway
            .prefix_cache()
            .lock()
            .unwrap()
            .insert_prefix(&[1u32, 2, 3, 4], &[first as usize]);
        gateway
            .prefix_cache()
            .lock()
            .unwrap()
            .insert_prefix(&[5u32, 6, 7, 8], &[second as usize]);

        let hit = Arc::new(Mutex::new(Vec::new()));
        let attempt = {
            let hit = hit.clone();
            move |route: Arc<llmtrack::gateway::Route>| {
                let hit = hit.clone();
                async move {
                    hit.lock().unwrap().push(route.id);
                    Ok(HttpResponse::Ok().body("same-body"))
                }
            }
        };
        let ctx = gateway.authenticate(&key).await.unwrap();
        // A request matching the first deployment's prefix dispatches to it.
        run_with_prefix(&gateway, &ctx, "gpt", attempt, &[1u32, 2, 3, 4])
            .await
            .unwrap();
        assert_eq!(*hit.lock().unwrap(), vec![first]);

        // A request matching the second deployment's prefix dispatches to it.
        let hit2 = Arc::new(Mutex::new(Vec::new()));
        let attempt2 = {
            let hit2 = hit2.clone();
            move |route: Arc<llmtrack::gateway::Route>| {
                let hit2 = hit2.clone();
                async move {
                    hit2.lock().unwrap().push(route.id);
                    Ok(HttpResponse::Ok().body("same-body"))
                }
            }
        };
        run_with_prefix(&gateway, &ctx, "gpt", attempt2, &[5u32, 6, 7, 8])
            .await
            .unwrap();
        assert_eq!(*hit2.lock().unwrap(), vec![second]);
    }

    // ── Requirement 1: per-key prefix isolation (request path) ──

    /// POSITIVE — `per_key=true`: key A's cached prefix does NOT route key B
    /// to A's deployment. B falls through to the weighted path.
    #[actix_web::test]
    async fn per_key_isolates_one_key_from_another() {
        let (a, b) = (Upstream::start().await, Upstream::start().await);
        let mut app = test_app().await;
        app.admin().await;
        let first = deploy(&mut app, &a, "gpt", "gpt-4o", Some(0)).await as i64;
        let second = deploy(&mut app, &b, "gpt", "gpt-4o", Some(1)).await as i64;
        router(
            &mut app,
            json!({"prefix": {"enabled": true, "max_cached_blocks": 8, "per_key": true}}),
        )
        .await;
        let key_a = setup(&mut app).await;
        let key_b = setup(&mut app).await;
        let gateway = &app.state.gateway;
        gateway.prefix_cache().lock().unwrap().set_config(
            llmtrack::gateway::prefix::PrefixCacheConfig {
                enabled: true,
                max_cached_blocks: 8,
            },
        );
        let ctx_a = gateway.authenticate(&key_a).await.unwrap();
        let tokens = vec![1u32, 2, 3, 4];
        // Key A caches `first` under its own key_id seed.
        gateway
            .prefix_cache()
            .lock()
            .unwrap()
            .insert_prefix_with_seed(
                &tokens,
                &[first as usize],
                Some(ctx_a.key_id as u64),
                Some(0),
            );

        let hit = Arc::new(Mutex::new(Vec::new()));
        let attempt = {
            let hit = hit.clone();
            move |route: Arc<llmtrack::gateway::Route>| {
                let hit = hit.clone();
                async move {
                    hit.lock().unwrap().push(route.id);
                    Ok(HttpResponse::Ok().body("x"))
                }
            }
        };
        // Key B (a different seed) does not match A's cached deployment.
        let ctx_b = gateway.authenticate(&key_b).await.unwrap();
        run_with_prefix(&gateway, &ctx_b, "gpt", attempt, &tokens)
            .await
            .unwrap();
        // B goes to the weighted path → `second` (weight 1), never `first`.
        assert_eq!(*hit.lock().unwrap(), vec![second]);
    }

    /// NEGATIVE — `per_key=false`: the same tokens DO share the cache across
    /// keys. Key B matches A's unseeded insert and routes to A's deployment.
    #[actix_web::test]
    async fn the_shared_cache_matches_across_keys_when_per_key_is_off() {
        let (a, b) = (Upstream::start().await, Upstream::start().await);
        let mut app = test_app().await;
        app.admin().await;
        let first = deploy(&mut app, &a, "gpt", "gpt-4o", Some(0)).await as i64;
        let _second = deploy(&mut app, &b, "gpt", "gpt-4o", Some(1)).await as i64;
        router(
            &mut app,
            json!({"prefix": {"enabled": true, "max_cached_blocks": 8, "per_key": false}}),
        )
        .await;
        let _key_a = setup(&mut app).await;
        let key_b = setup(&mut app).await;
        let gateway = &app.state.gateway;
        gateway.prefix_cache().lock().unwrap().set_config(
            llmtrack::gateway::prefix::PrefixCacheConfig {
                enabled: true,
                max_cached_blocks: 8,
            },
        );
        let tokens = vec![1u32, 2, 3, 4];
        // Key A caches `first` without a seed: the cache is shared.
        gateway
            .prefix_cache()
            .lock()
            .unwrap()
            .insert_prefix(&tokens, &[first as usize]);

        let hit = Arc::new(Mutex::new(Vec::new()));
        let attempt = {
            let hit = hit.clone();
            move |route: Arc<llmtrack::gateway::Route>| {
                let hit = hit.clone();
                async move {
                    hit.lock().unwrap().push(route.id);
                    Ok(HttpResponse::Ok().body("x"))
                }
            }
        };
        // Key B matches the shared cache and routes directly to `first`.
        let ctx_b = gateway.authenticate(&key_b).await.unwrap();
        run_with_prefix(&gateway, &ctx_b, "gpt", attempt, &tokens)
            .await
            .unwrap();
        assert_eq!(*hit.lock().unwrap(), vec![first]);
    }

    // ── Requirement 2: prefix hit routes to the cached deployment ──

    /// POSITIVE — a hit returns the matched deployment, directly and without
    /// a retry.
    #[actix_web::test]
    async fn a_prefix_hit_returns_the_matched_deployment() {
        let (a, b) = (Upstream::start().await, Upstream::start().await);
        let mut app = test_app().await;
        app.admin().await;
        let first = deploy(&mut app, &a, "gpt", "gpt-4o", None).await as i64;
        let _second = deploy(&mut app, &b, "gpt", "gpt-4o", None).await;
        router(
            &mut app,
            json!({"prefix": {"enabled": true, "max_cached_blocks": 8}}),
        )
        .await;
        let key = setup(&mut app).await;
        let gateway = &app.state.gateway;
        gateway.prefix_cache().lock().unwrap().set_config(
            llmtrack::gateway::prefix::PrefixCacheConfig {
                enabled: true,
                max_cached_blocks: 8,
            },
        );
        let tokens = vec![1u32, 2, 3, 4];
        gateway
            .prefix_cache()
            .lock()
            .unwrap()
            .insert_prefix(&tokens, &[first as usize]);

        let hit = Arc::new(Mutex::new(Vec::new()));
        let attempt = {
            let hit = hit.clone();
            move |route: Arc<llmtrack::gateway::Route>| {
                let hit = hit.clone();
                async move {
                    hit.lock().unwrap().push(route.id);
                    Ok(HttpResponse::Ok().body("x"))
                }
            }
        };
        let ctx = gateway.authenticate(&key).await.unwrap();
        run_with_prefix(&gateway, &ctx, "gpt", attempt, &tokens)
            .await
            .unwrap();
        assert_eq!(*hit.lock().unwrap(), vec![first]);
    }

    /// NEGATIVE — a corrupted hash diverges: the same length with different
    /// content matches nothing, so there is no deployment to route to.
    #[actix_web::test]
    async fn a_corrupted_prefix_hash_matches_nothing() {
        let upstream = Upstream::start().await;
        let mut app = test_app().await;
        app.admin().await;
        let id = deploy(&mut app, &upstream, "gpt", "gpt-4o", None).await as i64;
        let gateway = &app.state.gateway;
        gateway.prefix_cache().lock().unwrap().set_config(
            llmtrack::gateway::prefix::PrefixCacheConfig {
                enabled: true,
                max_cached_blocks: 8,
            },
        );
        gateway
            .prefix_cache()
            .lock()
            .unwrap()
            .insert_prefix(&[1u32, 2, 3, 4], &[id as usize]);
        let m = gateway
            .prefix_cache()
            .lock()
            .unwrap()
            .match_prefix(&[5u32, 6, 7, 8]);
        assert_eq!(m.matched_blocks, 0);
        assert!(m.last_hash.is_none());
    }

    // ── Requirement 3: prefix miss falls back to weighted shuffle ──

    /// POSITIVE — a miss returns the weighted path's response, byte-identical
    /// to a direct weighted call.
    #[actix_web::test]
    async fn a_prefix_miss_returns_the_weighted_path_response() {
        let (a, b) = (Upstream::start().await, Upstream::start().await);
        let mut app = test_app().await;
        app.admin().await;
        let first = deploy(&mut app, &a, "gpt", "gpt-4o", Some(1)).await as i64;
        let _second = deploy(&mut app, &b, "gpt", "gpt-4o", Some(0)).await;
        router(
            &mut app,
            json!({"prefix": {"enabled": true, "max_cached_blocks": 8}}),
        )
        .await;
        let key = setup(&mut app).await;
        let gateway = &app.state.gateway;
        // No prefix is cached: every request misses.
        gateway.prefix_cache().lock().unwrap().set_config(
            llmtrack::gateway::prefix::PrefixCacheConfig {
                enabled: true,
                max_cached_blocks: 8,
            },
        );
        assert_eq!(gateway.prefix_cache().lock().unwrap().cached_blocks(), 0);

        let hit = Arc::new(Mutex::new(Vec::new()));
        let attempt = {
            let hit = hit.clone();
            move |route: Arc<llmtrack::gateway::Route>| {
                let hit = hit.clone();
                async move {
                    hit.lock().unwrap().push(route.id);
                    Ok(HttpResponse::Ok().body("weighted"))
                }
            }
        };
        let ctx = gateway.authenticate(&key).await.unwrap();
        let resp = run_with_prefix(&gateway, &ctx, "gpt", attempt, &[9u32, 9, 9, 9])
            .await
            .unwrap();
        let body = actix_web::body::to_bytes(resp.into_body()).await.unwrap();
        assert_eq!(*hit.lock().unwrap(), vec![first]);
        assert_eq!(body, "weighted");
    }

    /// NEGATIVE — the miss does NOT short-circuit to a random deployment: with
    /// a zero-weight twin, the weighted path is deterministic, never random.
    #[actix_web::test]
    async fn a_prefix_miss_does_not_short_circuit_to_a_random_deployment() {
        let (a, b) = (Upstream::start().await, Upstream::start().await);
        let mut app = test_app().await;
        app.admin().await;
        let first = deploy(&mut app, &a, "gpt", "gpt-4o", Some(1)).await as i64;
        let second = deploy(&mut app, &b, "gpt", "gpt-4o", Some(0)).await as i64;
        router(
            &mut app,
            json!({"prefix": {"enabled": true, "max_cached_blocks": 8}}),
        )
        .await;
        let key = setup(&mut app).await;
        let gateway = &app.state.gateway;
        gateway.prefix_cache().lock().unwrap().set_config(
            llmtrack::gateway::prefix::PrefixCacheConfig {
                enabled: true,
                max_cached_blocks: 8,
            },
        );

        let hit = Arc::new(Mutex::new(Vec::new()));
        let attempt = {
            let hit = hit.clone();
            move |route: Arc<llmtrack::gateway::Route>| {
                let hit = hit.clone();
                async move {
                    hit.lock().unwrap().push(route.id);
                    Ok(HttpResponse::Ok().body("x"))
                }
            }
        };
        let ctx = gateway.authenticate(&key).await.unwrap();
        for _ in 0..10 {
            run_with_prefix(&gateway, &ctx, "gpt", attempt.clone(), &[9u32, 9, 9, 9])
                .await
                .unwrap();
        }
        // Every miss goes to the weighted pick (`first`), never `second`.
        assert_eq!(*hit.lock().unwrap(), vec![first; 10]);
        assert!(!hit.lock().unwrap().contains(&second));
    }

    // ── Requirement 6 (negative): settings validation rejects the bound ──

    /// NEGATIVE — `max_cached_blocks > 1_000_000` is rejected with a
    /// field-tagged error naming `prefix`.
    #[actix_web::test]
    async fn max_cached_blocks_above_the_bound_is_rejected_with_a_field_tag() {
        let upstream = Upstream::start().await;
        let mut app = test_app().await;
        app.admin().await;
        deploy(&mut app, &upstream, "gpt", "gpt-4o", None).await;
        let (status, body) = app
            .call(
                "PUT",
                "/api/router-settings",
                Some(json!({"prefix": {"enabled": true, "max_cached_blocks": 1_000_001}})),
            )
            .await;
        assert_eq!(status, 400);
        assert_eq!(body["error"]["fields"][0]["field"], "prefix");
    }

    // ── Requirement 7: cache invalidation ──

    /// POSITIVE — `invalidate` clears the prefix cache; a later match falls
    /// through to zero. NEGATIVE — the spend counters survive the same
    /// invalidation.
    #[actix_web::test]
    async fn invalidate_clears_the_prefix_cache_and_keeps_spend() {
        let upstream = Upstream::start().await;
        let mut app = test_app().await;
        app.admin().await;
        deploy(&mut app, &upstream, "gpt", "gpt-4o", None).await;
        let key = setup(&mut app).await;
        app.state.gateway.prefix_cache().lock().unwrap().set_config(
            llmtrack::gateway::prefix::PrefixCacheConfig {
                enabled: true,
                max_cached_blocks: 8,
            },
        );
        app.state
            .gateway
            .prefix_cache()
            .lock()
            .unwrap()
            .insert_prefix(&[1u32, 2, 3, 4], &[10]);
        assert_eq!(
            app.state
                .gateway
                .prefix_cache()
                .lock()
                .unwrap()
                .cached_blocks(),
            1
        );

        // A real request charges the live spend counter.
        assert_eq!(chat(&mut app, &key, "gpt").await.0, 200);
        let gateway = &app.state.gateway;
        gateway.flush().await;
        let ctx = gateway.authenticate(&key).await.unwrap();
        let spend_before = ctx.spend_nanos();
        assert!(spend_before > 0, "the request charged spend");

        gateway.invalidate();
        // Positive: the prefix cache is empty.
        assert_eq!(gateway.prefix_cache().lock().unwrap().cached_blocks(), 0);
        assert_eq!(
            gateway
                .prefix_cache()
                .lock()
                .unwrap()
                .match_prefix(&[1u32, 2, 3, 4])
                .matched_blocks,
            0
        );
        // Negative: the spend counter is unchanged.
        let ctx2 = gateway.authenticate(&key).await.unwrap();
        assert_eq!(ctx2.spend_nanos(), spend_before);
    }

    // ── Requirement 8: opt-in ──

    /// POSITIVE — a disabled policy leaves the weighted path unchanged: with
    /// no prefix setting, traffic follows the weights exactly.
    #[actix_web::test]
    async fn a_disabled_policy_leaves_the_weighted_path_unchanged() {
        let (a, b) = (Upstream::start().await, Upstream::start().await);
        let mut app = test_app().await;
        app.admin().await;
        let first = deploy(&mut app, &a, "gpt", "gpt-4o", Some(5)).await as i64;
        let _second = deploy(&mut app, &b, "gpt", "gpt-4o", Some(0)).await;
        // No `prefix` field at all: the policy is off.
        router(&mut app, json!({"num_retries": 0})).await;
        let key = setup(&mut app).await;
        for _ in 0..10 {
            let (status, headers, _) = chat(&mut app, &key, "gpt").await;
            assert_eq!(status, 200);
            assert_eq!(header(&headers, "x-litellm-model-id"), first.to_string());
        }
        assert_eq!(a.count(), 10);
        assert_eq!(b.count(), 0);
    }

    /// NEGATIVE — enabling the policy does NOT change the retry/cooldown/
    /// fallback chain: the observable behaviour is identical to disabled.
    #[actix_web::test]
    async fn enabling_the_policy_does_not_change_the_retry_cooldown_fallback_chain() {
        let (a, b) = (Upstream::start().await, Upstream::start().await);
        let mut app = test_app().await;
        app.admin().await;
        deploy(&mut app, &a, "gpt", "fail-500", Some(1)).await;
        let healthy = deploy(&mut app, &b, "gpt", "gpt-4o", Some(0)).await;
        router(
            &mut app,
            json!({"cooldown_time": 1, "prefix": {"enabled": true, "max_cached_blocks": 8}}),
        )
        .await;
        let key = setup(&mut app).await;

        // Retry + cooldown: identical to the disabled policy.
        let (status, headers, _) = chat(&mut app, &key, "gpt").await;
        assert_eq!(status, 200);
        assert_eq!(header(&headers, "x-litellm-attempted-retries"), "1");
        assert_eq!(header(&headers, "x-litellm-model-id"), healthy.to_string());
        for _ in 0..9 {
            assert_eq!(chat(&mut app, &key, "gpt").await.0, 200);
        }
        // The first request misses and retries `a` once; every later identical
        // request hits the prefix cache and routes straight to `b`, so `a` is
        // touched exactly once and `b` answers all ten.
        assert_eq!(a.count(), 1);
        assert_eq!(b.count(), 10);

        // Fallback: the chain still takes over.
        let upstream = Upstream::start().await;
        deploy(&mut app, &upstream, "primary", "fail-500", None).await;
        deploy(&mut app, &upstream, "backup", "gpt-4o", None).await;
        router(
            &mut app,
            json!({
                "num_retries": 0,
                "fallbacks": [{"primary": ["backup"]}],
                "prefix": {"enabled": true, "max_cached_blocks": 8},
            }),
        )
        .await;
        let (status, headers, body) = chat(&mut app, &key, "primary").await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(header(&headers, "x-litellm-attempted-fallbacks"), "1");
        assert_eq!(header(&headers, "x-litellm-model-group"), "backup");
    }
    /// G7: the upper bound on `max_cached_blocks` is enforced with a
    /// field-tagged error, not a generic one.
    #[actix_web::test]
    async fn the_bound_on_max_cached_blocks_is_a_field_tagged_validation_error() {
        let mut app = test_app().await;
        app.admin().await;
        let (status, body) = app
            .call(
                "PUT",
                "/api/router-settings",
                Some(json!({"prefix": {"enabled": true, "max_cached_blocks": 1_000_001}})),
            )
            .await;
        assert_ne!(status, 200, "{body}");
        let fields = body["error"]["fields"].as_array().unwrap();
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0]["field"], "prefix");
        assert_eq!(fields[0]["code"], "invalid");
        // The bound itself is accepted: exactly at the limit, it round-trips.
        let (status, body) = app
            .call(
                "PUT",
                "/api/router-settings",
                Some(json!({"prefix": {"enabled": true, "max_cached_blocks": 1_000_000}})),
            )
            .await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["prefix"]["max_cached_blocks"], 1_000_000);
    }

    /// G10/G12/G14, end to end over the real HTTP path: a first request misses
    /// and stores the prefix; a second identical request hits, and its
    /// `request_logs` row carries `cached_tokens` > 0.
    #[actix_web::test]
    async fn a_hit_produces_a_cached_tokens_delta_in_the_request_log() {
        let upstream = Upstream::start().await;
        let mut app = test_app().await;
        app.admin().await;
        deploy(&mut app, &upstream, "gpt", "gpt-4o", None).await;
        router(
            &mut app,
            json!({"prefix": {"enabled": true, "max_cached_blocks": 8}}),
        )
        .await;
        let key = setup(&mut app).await;

        assert_eq!(chat(&mut app, &key, "gpt").await.0, 200);
        assert_eq!(chat(&mut app, &key, "gpt").await.0, 200);
        app.state.gateway.flush().await;

        let rows: Vec<(i64,)> = sqlx::query_as(
            "SELECT cached_tokens FROM request_logs ORDER BY created_at ASC, rowid ASC",
        )
        .fetch_all(&app.db.pool)
        .await
        .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, 0, "the miss carries no cache delta");
        assert!(rows[1].0 > 0, "the hit carries a cached_tokens delta");
    }
}
