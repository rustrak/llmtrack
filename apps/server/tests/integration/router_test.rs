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

/// Two deployments of `gpt`, conversation affinity on, and a key.
async fn twins<S>(app: &mut TestApp<S>, a: &Upstream, b: &Upstream) -> (i64, i64, String)
where
    S: Service<Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    app.admin().await;
    let first = deploy(app, a, "gpt", "gpt-4o", None).await;
    let second = deploy(app, b, "gpt", "gpt-4o", None).await;
    router(app, json!({"conversation_affinity": true})).await;
    let key = setup(app).await;
    (first, second, key)
}

/// Sends `body` to `path` and says which deployment answered.
async fn answered_by<S>(
    app: &mut TestApp<S>,
    key: &str,
    path: &str,
    body: Value,
    headers: &[(&str, &str)],
) -> i64
where
    S: Service<Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    let auth = format!("Bearer {key}");
    let mut all = vec![("Authorization", auth.as_str())];
    all.extend_from_slice(headers);
    let (status, headers, body) = app.call_full("POST", path, Some(body), &all).await;
    assert_eq!(status, 200, "{body}");
    header(&headers, "x-litellm-model-id").parse().unwrap()
}

/// The conversation that opens with `opening`, `turns` replies in.
fn conversation(opening: &str, turns: usize) -> Value {
    let mut messages = vec![
        json!({"role": "system", "content": "You are helpful."}),
        json!({"role": "user", "content": opening}),
    ];
    for n in 0..turns {
        messages.push(json!({"role": "assistant", "content": format!("reply {n}")}));
        messages.push(json!({"role": "user", "content": format!("question {n}")}));
    }
    json!({"model": "gpt", "messages": messages})
}

const CHAT: &str = "/v1/chat/completions";

async fn turn<S>(app: &mut TestApp<S>, key: &str, opening: &str, turns: usize) -> i64
where
    S: Service<Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    answered_by(app, key, CHAT, conversation(opening, turns), &[]).await
}

#[actix_web::test]
async fn a_conversation_stays_on_its_deployment_and_others_are_spread() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    let (_, _, key) = twins(&mut app, &a, &b).await;

    let mut used = std::collections::HashSet::new();
    for n in 0..20 {
        // Same system prompt, same first letter: still different conversations.
        let opening = format!("Tell me about {n}");
        let first = turn(&mut app, &key, &opening, 0).await;
        for turns in 1..6 {
            assert_eq!(turn(&mut app, &key, &opening, turns).await, first);
        }
        used.insert(first);
    }
    assert_eq!(used.len(), 2, "new conversations go to both deployments");
}

#[actix_web::test]
async fn conversations_are_spread_unless_affinity_is_on() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    let (_, _, key) = twins(&mut app, &a, &b).await;
    router(&mut app, json!({})).await;
    for turns in 0..40 {
        turn(&mut app, &key, "Hello", turns).await;
    }
    assert!(a.count() > 0 && b.count() > 0);
}

#[actix_web::test]
async fn a_conversation_moves_when_its_deployment_fails_and_stays_there() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    let (first, second, key) = twins(&mut app, &a, &b).await;
    let pinned = turn(&mut app, &key, "Hello", 0).await;
    let other = if pinned == first { second } else { first };
    let path = format!("/api/models/{pinned}");

    // Saving a model drops the routing cache, not where conversations live.
    let broken = json!({"upstream_model": "fail-500"});
    assert_eq!(app.call("PATCH", &path, Some(broken)).await.0, 200);
    let (status, headers, _) = app
        .call_full(
            "POST",
            CHAT,
            Some(conversation("Hello", 1)),
            &[("Authorization", &format!("Bearer {key}"))],
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(header(&headers, "x-litellm-attempted-retries"), "1");
    assert_eq!(header(&headers, "x-litellm-model-id"), other.to_string());

    let fixed = json!({"upstream_model": "gpt-4o"});
    assert_eq!(app.call("PATCH", &path, Some(fixed)).await.0, 200);
    for turns in 2..12 {
        assert_eq!(turn(&mut app, &key, "Hello", turns).await, other);
    }
}

#[actix_web::test]
async fn a_conversation_skips_its_deployment_while_it_cools_down() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    let (_, _, key) = twins(&mut app, &a, &b).await;
    let pinned = turn(&mut app, &key, "Hello", 0).await;
    let path = format!("/api/models/{pinned}");
    let limited = json!({"upstream_model": "rate-limited"});
    assert_eq!(app.call("PATCH", &path, Some(limited)).await.0, 200);
    // Another conversation finds out.
    for n in 0..20 {
        turn(&mut app, &key, &format!("other {n}"), 0).await;
    }
    let before = a.count() + b.count();
    assert_ne!(turn(&mut app, &key, "Hello", 1).await, pinned);
    assert_eq!(a.count() + b.count(), before + 1, "answered at once");
}

/// Weight 0 is how a deployment is drained, or kept as a spare.
#[actix_web::test]
async fn a_conversation_leaves_a_deployment_that_gets_no_traffic() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    let (first, second, key) = twins(&mut app, &a, &b).await;
    let pinned = turn(&mut app, &key, "Hello", 0).await;
    let other = if pinned == first { second } else { first };
    for (id, weight) in [(pinned, 0), (other, 1)] {
        let (status, _) = app
            .call(
                "PATCH",
                &format!("/api/models/{id}"),
                Some(json!({"weight": weight})),
            )
            .await;
        assert_eq!(status, 200);
    }
    assert_eq!(turn(&mut app, &key, "Hello", 1).await, other);
}

#[actix_web::test]
async fn a_deleted_deployment_lets_its_conversations_go() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    let (_, _, key) = twins(&mut app, &a, &b).await;
    let pinned = turn(&mut app, &key, "Hello", 0).await;
    let (status, _) = app
        .call("DELETE", &format!("/api/models/{pinned}"), None)
        .await;
    assert!(status < 300);
    assert_ne!(turn(&mut app, &key, "Hello", 1).await, pinned);
}

#[actix_web::test]
async fn a_session_id_names_the_conversation() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    let (_, _, key) = twins(&mut app, &a, &b).await;
    for name in [
        "x-litellm-session-id",
        "x-claude-code-session-id",
        "x-session-id",
        "session-id",
    ] {
        let mut used = std::collections::HashSet::new();
        for n in 0..12 {
            let body = conversation(&format!("{name} {n}"), 0);
            used.insert(answered_by(&mut app, &key, CHAT, body, &[(name, "s-1")]).await);
        }
        assert_eq!(used.len(), 1, "{name}");
    }
    for field in ["metadata", "litellm_metadata"] {
        let mut used = std::collections::HashSet::new();
        for n in 0..12 {
            let mut body = conversation(&format!("{field} {n}"), 0);
            body[field] = json!({"session_id": "s-2"});
            used.insert(answered_by(&mut app, &key, CHAT, body, &[]).await);
        }
        assert_eq!(used.len(), 1, "{field}");
    }
    // One opening, many sessions: a template is not one conversation.
    let mut used = std::collections::HashSet::new();
    for n in 0..30 {
        let id = format!("many-{n}");
        let body = conversation("Summarise this", 0);
        let headers = [("x-litellm-session-id", id.as_str())];
        used.insert(answered_by(&mut app, &key, CHAT, body, &headers).await);
    }
    assert_eq!(used.len(), 2);
}

#[actix_web::test]
async fn two_keys_do_not_share_a_conversation() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    let (_, _, _) = twins(&mut app, &a, &b).await;
    let mut used = std::collections::HashSet::new();
    for _ in 0..30 {
        let key = setup(&mut app).await;
        used.insert(turn(&mut app, &key, "Hello", 0).await);
    }
    assert_eq!(used.len(), 2);
}

#[actix_web::test]
async fn every_conversation_endpoint_keeps_its_deployment() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    let (_, _, key) = twins(&mut app, &a, &b).await;
    let key_id = app.call("GET", "/api/keys", None).await.1["data"][0]["id"].clone();
    let history = |turns: usize| conversation("Hello", turns)["messages"].clone();

    let mut playground = std::collections::HashSet::new();
    let mut messages = std::collections::HashSet::new();
    let mut responses = std::collections::HashSet::new();
    for turns in 0..12 {
        let chat = json!({"key_id": key_id, "model": "gpt", "messages": history(turns)});
        playground.insert(answered_by(&mut app, &key, "/api/playground/chat", chat, &[]).await);

        let turns_only = history(turns).as_array().unwrap()[1..].to_vec();
        let body = json!({"model": "gpt", "max_tokens": 9, "system": "You are helpful.",
                          "messages": turns_only});
        messages.insert(answered_by(&mut app, &key, "/v1/messages", body, &[]).await);

        // The first turn is usually a bare string, the next ones a list.
        let input = if turns == 0 {
            json!("Hi there")
        } else {
            json!([{"role": "user", "content": [{"type": "input_text", "text": "Hi there"}]},
                   {"role": "user", "content": format!("question {turns}")}])
        };
        let body = json!({"model": "gpt", "input": input});
        responses.insert(answered_by(&mut app, &key, "/v1/responses", body, &[]).await);
    }
    assert_eq!(playground.len(), 1, "playground");
    assert_eq!(messages.len(), 1, "messages");
    assert_eq!(responses.len(), 1, "responses");

    let mut embeddings = std::collections::HashSet::new();
    for _ in 0..30 {
        let body = json!({"model": "gpt", "input": "Hello"});
        embeddings.insert(answered_by(&mut app, &key, "/v1/embeddings", body, &[]).await);
    }
    assert_eq!(embeddings.len(), 2, "embeddings are not conversations");
}

#[actix_web::test]
async fn a_streamed_conversation_keeps_its_deployment() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    let (_, _, key) = twins(&mut app, &a, &b).await;
    let auth = format!("Bearer {key}");
    for turns in 0..12 {
        let mut body = conversation("Hello", turns);
        body["stream"] = json!(true);
        let (status, _) = app.call_text(CHAT, body, &[("Authorization", &auth)]).await;
        assert_eq!(status, 200);
    }
    assert_eq!(a.count().max(b.count()), 12);
}

#[actix_web::test]
async fn a_fallback_model_keeps_the_conversation_too() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    let (_, _, key) = twins(&mut app, &a, &b).await;
    let broken = Upstream::start().await;
    deploy(&mut app, &broken, "primary", "fail-500", None).await;
    router(
        &mut app,
        json!({"num_retries": 0, "conversation_affinity": true,
               "fallbacks": [{"primary": ["gpt"]}]}),
    )
    .await;
    let mut used = std::collections::HashSet::new();
    for turns in 0..12 {
        let mut body = conversation("Hello", turns);
        body["model"] = json!("primary");
        used.insert(answered_by(&mut app, &key, CHAT, body, &[]).await);
    }
    assert_eq!(used.len(), 1);
}

/// Few-shot prompts and templates open alike but are not one conversation.
#[actix_web::test]
async fn requests_that_only_open_alike_are_spread() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    let (_, _, key) = twins(&mut app, &a, &b).await;
    let mut used = std::collections::HashSet::new();
    for n in 0..30 {
        let mut body = conversation("An example", 1);
        body["messages"][3]["content"] = json!(format!("The real question, {n}"));
        used.insert(answered_by(&mut app, &key, CHAT, body, &[]).await);
    }
    assert_eq!(used.len(), 2);
}

/// Clients drop reasoning from old turns and edit the last message.
#[actix_web::test]
async fn a_conversation_is_found_by_the_turns_it_still_has() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    let (_, _, key) = twins(&mut app, &a, &b).await;
    for n in 0..10 {
        let opening = format!("Hello {n}");
        let first = turn(&mut app, &key, &opening, 0).await;
        assert_eq!(turn(&mut app, &key, &opening, 1).await, first);
        let mut edited = conversation(&opening, 2);
        edited["messages"][3]["content"] = json!("changed my mind");
        assert_eq!(answered_by(&mut app, &key, CHAT, edited, &[]).await, first);
    }
}

/// A stored response only exists where it was made, so this needs no setting.
#[actix_web::test]
async fn a_response_is_continued_where_it_was_made() {
    let (a, b) = (Upstream::start().await, Upstream::start().await);
    let mut app = test_app().await;
    app.admin().await;
    for upstream in [&a, &b] {
        let model = json!({"name": "gpt", "provider": "openai", "upstream_model": "gpt-4o",
                           "api_base": upstream.base, "api_key": "sk-test"});
        assert_eq!(app.call("POST", "/api/models", Some(model)).await.0, 201);
    }
    let key = setup(&mut app).await;
    let auth = format!("Bearer {key}");
    let mut used = std::collections::HashSet::new();
    for n in 0..24 {
        let id = format!("resp_{n}");
        let (before_a, before_b) = (a.count(), b.count());
        let (status, _) = app
            .call_text(
                "/v1/responses",
                json!({"model": "gpt", "input": "Hi", "stream": n % 2 == 0,
                       "metadata": {"reply_id": id}}),
                &[("Authorization", &auth)],
            )
            .await;
        assert_eq!(status, 200);
        let on_a = a.count() > before_a;
        used.insert(on_a);
        let next = json!({"model": "gpt", "input": "And?", "previous_response_id": id});
        answered_by(&mut app, &key, "/v1/responses", next, &[]).await;
        assert_eq!(
            (a.count() - before_a, b.count() - before_b),
            if on_a { (2, 0) } else { (0, 2) }
        );
    }
    assert_eq!(used.len(), 2);
}

/// Another replica, or this one restarted, sends a session to the same place.
#[actix_web::test]
async fn a_session_needs_no_memory() {
    let mut runs = Vec::new();
    for _ in 0..2 {
        let (a, b) = (Upstream::start().await, Upstream::start().await);
        let mut app = test_app().await;
        let (_, _, key) = twins(&mut app, &a, &b).await;
        let mut run = Vec::new();
        for n in 0..20 {
            let id = format!("session-{n}");
            let headers = [("x-litellm-session-id", id.as_str())];
            run.push(answered_by(&mut app, &key, CHAT, conversation("Hi", 0), &headers).await);
        }
        runs.push(run);
    }
    assert_eq!(runs[0], runs[1]);
}
