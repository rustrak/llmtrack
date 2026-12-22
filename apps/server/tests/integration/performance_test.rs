//! Time to first token, and the performance report built on the request log.

use crate::common::upstream::Upstream;
use crate::common::{test_app, TestApp};
use crate::integration::keys_test::create_team;
use crate::integration::proxy_test::{chat, key_for};
use crate::integration::usage_test::key;
use chrono::{DateTime, Duration, SecondsFormat, TimeZone, Utc};
use serde_json::{json, Value};

/// `(ttft_ms, latency_ms)` of the only logged request.
async fn timing<S>(app: &TestApp<S>) -> (Option<i64>, i64) {
    app.state.gateway.flush().await;
    sqlx::query_as("SELECT ttft_ms, latency_ms FROM request_logs")
        .fetch_one(&app.db.pool)
        .await
        .unwrap()
}

/// Streams from the `paced` model through `path` and checks that the first
/// token is timed at the first word: after the opening event (sent at once)
/// and before the second word, 150 ms later.
async fn first_word_is_timed(provider: &str, path: &str, body: Value) {
    let upstream = Upstream::start().await;
    let mut app = test_app().await;
    let key = key_for(&mut app, &upstream, provider, "m", "paced").await;
    let (status, text) = app
        .call_text(path, body, &[("Authorization", &format!("Bearer {key}"))])
        .await;
    assert_eq!(status, 200, "{text}");

    let (ttft, latency) = timing(&app).await;
    let ttft = ttft.unwrap_or_else(|| panic!("{provider} {path}: no ttft"));
    assert!(
        ttft >= 140,
        "{provider} {path}: {ttft} ms is the opening event"
    );
    assert!(
        latency - ttft >= 140,
        "{provider} {path}: {ttft} of {latency} ms is not the first word"
    );
}

fn streamed_chat() -> Value {
    let mut body = chat("m");
    body["stream"] = json!(true);
    body
}

#[actix_web::test]
async fn a_stream_times_its_first_token_in_every_dialect() {
    let messages = json!({"model": "m", "max_tokens": 50, "stream": true,
        "messages": [{"role": "user", "content": "Say hello"}]});
    let responses = json!({"model": "m", "stream": true, "input": "Say hello"});
    let completion = json!({"model": "m", "stream": true, "prompt": "Say hello"});
    for provider in ["openai", "anthropic", "groq"] {
        first_word_is_timed(provider, "/v1/chat/completions", streamed_chat()).await;
        first_word_is_timed(provider, "/v1/messages", messages.clone()).await;
        first_word_is_timed(provider, "/v1/responses", responses.clone()).await;
    }
    first_word_is_timed("openai", "/v1/completions", completion).await;
}

#[actix_web::test]
async fn a_reply_that_is_not_streamed_has_no_first_token() {
    let upstream = Upstream::start().await;
    let mut app = test_app().await;
    let key = key_for(&mut app, &upstream, "openai", "m", "gpt-4o").await;
    let auth = format!("Bearer {key}");
    app.call_with(
        "POST",
        "/v1/chat/completions",
        Some(chat("m")),
        &[("Authorization", &auth)],
    )
    .await;
    assert_eq!(timing(&app).await.0, None);
}

#[actix_web::test]
async fn the_log_shows_the_first_token() {
    let upstream = Upstream::start().await;
    let mut app = test_app().await;
    let key = key_for(&mut app, &upstream, "openai", "m", "paced").await;
    let auth = format!("Bearer {key}");
    app.call_text(
        "/v1/chat/completions",
        streamed_chat(),
        &[("Authorization", &auth)],
    )
    .await;
    app.state.gateway.flush().await;
    let (_, logs) = app.call("GET", "/api/logs", None).await;
    assert!(
        logs["data"][0]["ttft_ms"].as_i64().unwrap() >= 140,
        "{logs}"
    );
}

/// One logged request, by when it started (ms after [`noon`]).
#[derive(Clone, Copy)]
struct Request {
    start: i64,
    latency: i64,
    ttft: Option<i64>,
    tokens: i64,
    reasoning: i64,
    status: i32,
    model: &'static str,
    model_id: Option<i64>,
}

const OK: Request = Request {
    start: 0,
    latency: 1000,
    ttft: None,
    tokens: 0,
    reasoning: 0,
    status: 200,
    model: "gpt-4o",
    model_id: Some(1),
};

fn noon() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 3, 4, 12, 0, 0).unwrap()
}

async fn log<S>(app: &TestApp<S>, team_id: i64, key_id: i64, r: Request) {
    sqlx::query(
        "INSERT INTO request_logs (request_id, team_id, key_id, model_name, provider, status_code,
             prompt_tokens, completion_tokens, reasoning_tokens, cost_nanos, latency_ms, ttft_ms,
             stream, error, created_at, model_id)
         VALUES ($1, $2, $3, $4, 'openai', $5, 10, $6, $7, 0, $8, $9, $10, NULL, $11, $12)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(team_id)
    .bind(key_id)
    .bind(r.model)
    .bind(r.status)
    .bind(r.tokens)
    .bind(r.reasoning)
    .bind(r.latency)
    .bind(r.ttft)
    .bind(r.ttft.is_some())
    .bind(noon() + Duration::milliseconds(r.start + r.latency))
    .bind(r.model_id)
    .execute(&app.db.pool)
    .await
    .unwrap();
}

/// The report's URL over `from..to`, in seconds after noon.
fn url(from: i64, to: i64) -> String {
    let at = |s: i64| (noon() + Duration::seconds(s)).to_rfc3339_opts(SecondsFormat::Millis, true);
    format!("/api/usage/performance?from={}&to={}", at(from), at(to))
}

#[actix_web::test]
async fn performance_by_the_second() {
    let mut app = test_app().await;
    app.admin().await;
    let team = create_team(&mut app, "Acme", &[]).await;
    let k = key(&mut app, team, "backend").await;
    // Two overlapping streams and a failure:
    //   A 0–4 s, first token at 2 s, 20 tokens over the last two seconds
    //   B 1–3 s, first token at 2 s, 30 tokens over its last second
    //   C fails at once, at 5 s
    log(
        &app,
        team,
        k,
        Request {
            latency: 4000,
            ttft: Some(2000),
            tokens: 20,
            ..OK
        },
    )
    .await;
    log(
        &app,
        team,
        k,
        Request {
            start: 1000,
            latency: 2000,
            ttft: Some(1000),
            tokens: 30,
            ..OK
        },
    )
    .await;
    log(
        &app,
        team,
        k,
        Request {
            start: 5000,
            latency: 10,
            status: 500,
            ..OK
        },
    )
    .await;

    let (status, report) = app.call("GET", &url(0, 10), None).await;
    assert_eq!(status, 200, "{report}");
    assert_eq!(report["bucket_seconds"], 1);
    let buckets = report["buckets"].as_array().unwrap();
    assert_eq!(buckets.len(), 10, "quiet seconds included");
    assert_eq!(buckets[0]["at"], "2026-03-04T12:00:00Z");

    let column =
        |name: &str| -> Vec<Value> { buckets[..6].iter().map(|b| b[name].clone()).collect() };
    assert_eq!(
        column("concurrency_peak"),
        [1, 2, 2, 1, 0, 1].map(|n| json!(n))
    );
    assert_eq!(
        column("tokens_per_second"),
        [0.0, 0.0, 40.0, 10.0, 0.0, 0.0].map(|n| json!(n)),
        "tokens fall where they were generated"
    );
    assert_eq!(
        column("concurrency_avg"),
        [1.0, 2.0, 2.0, 1.0, 0.0, 0.01].map(|n| json!(n))
    );
    // Requests count in the second they finished: A at 4.000, B at 3.000.
    assert_eq!(column("requests"), [0, 0, 0, 1, 1, 1].map(|n| json!(n)));
    assert_eq!(buckets[5]["failed_requests"], 1);
    assert_eq!(buckets[3]["ttft_p50_ms"], 1000);
    assert_eq!(buckets[0]["latency_p50_ms"], Value::Null);
    assert_eq!(
        buckets[5]["latency_p50_ms"],
        Value::Null,
        "a failure is no latency"
    );

    let totals = &report["totals"];
    assert_eq!(totals["requests"], 3);
    assert_eq!(totals["failed_requests"], 1);
    assert_eq!(totals["latency_p50_ms"], 2000);
    assert_eq!(totals["latency_p95_ms"], 4000);
    assert_eq!(totals["ttft_p95_ms"], 2000);
    assert_eq!(totals["concurrency_peak"], 2);
    assert_eq!(
        totals["tokens_per_second"], 5.0,
        "50 tokens over ten seconds"
    );
    assert_eq!(
        totals["request_tokens_per_second"], 10.0,
        "the median of 10 and 30"
    );
}

#[actix_web::test]
async fn requests_across_the_edges_count_only_what_falls_inside() {
    let mut app = test_app().await;
    app.admin().await;
    let team = create_team(&mut app, "Acme", &[]).await;
    let k = key(&mut app, team, "backend").await;
    // Not streamed: 40 tokens spread over 0–4 s.
    log(
        &app,
        team,
        k,
        Request {
            latency: 4000,
            tokens: 40,
            ..OK
        },
    )
    .await;

    let (_, middle) = app.call("GET", &url(1, 3), None).await;
    assert_eq!(middle["totals"]["requests"], 0, "it finished later");
    assert_eq!(middle["totals"]["tokens_per_second"], 10.0);
    assert_eq!(middle["totals"]["concurrency_peak"], 1);
    let (_, after) = app.call("GET", &url(5, 8), None).await;
    assert_eq!(after["totals"]["concurrency_peak"], 0);
}

#[actix_web::test]
async fn hidden_reasoning_is_generated_before_the_first_token() {
    let mut app = test_app().await;
    app.admin().await;
    let team = create_team(&mut app, "Acme", &[]).await;
    let k = key(&mut app, team, "backend").await;
    log(
        &app,
        team,
        k,
        Request {
            latency: 4000,
            ttft: Some(3900),
            tokens: 400,
            reasoning: 390,
            ..OK
        },
    )
    .await;
    let (_, report) = app.call("GET", &url(0, 10), None).await;
    assert_eq!(
        report["totals"]["request_tokens_per_second"], 100.0,
        "not 4000"
    );
}

#[actix_web::test]
async fn performance_splits_by_deployment_and_filters() {
    let upstream = Upstream::start().await;
    let mut app = test_app().await;
    app.admin().await;
    let mut ids = Vec::new();
    for host in ["one", "two"] {
        let (_, model) = app
            .call(
                "POST",
                "/api/models",
                Some(json!({"name": "llama", "provider": "openai", "upstream_model": format!("llama-{host}"),
                    "api_base": upstream.base, "api_key": "x"})),
            )
            .await;
        ids.push(model["id"].as_i64().unwrap());
    }
    let team = create_team(&mut app, "Acme", &[]).await;
    let k = key(&mut app, team, "backend").await;
    let other = key(&mut app, team, "other").await;
    let to = |id, latency| Request {
        model: "llama",
        model_id: Some(id),
        latency,
        ..OK
    };
    log(&app, team, k, to(ids[0], 1000)).await;
    log(&app, team, k, to(ids[0], 1000)).await;
    log(&app, team, k, to(ids[1], 3000)).await;
    log(
        &app,
        team,
        other,
        Request {
            model: "gone",
            model_id: Some(999),
            ..OK
        },
    )
    .await;

    let (_, report) = app.call("GET", &url(0, 10), None).await;
    let split = report["by_deployment"].as_array().unwrap();
    assert_eq!(split.len(), 3, "{report}");
    assert_eq!(split[0]["model_id"], ids[0], "busiest first");
    assert_eq!(split[0]["model_name"], "llama");
    assert_eq!(split[0]["upstream_model"], "llama-one");
    assert_eq!(split[0]["concurrency_peak"], 2);
    let gone = split.iter().find(|d| d["model_id"] == 999).unwrap();
    assert_eq!(gone["model_name"], "gone");
    assert_eq!(
        gone["upstream_model"],
        Value::Null,
        "its deployment was deleted"
    );

    for (filter, requests) in [
        (format!("model_id={}", ids[1]), 1),
        ("model=llama".to_string(), 3),
        ("exclude_model=llama".to_string(), 1),
        (format!("exclude_key_id={k}"), 1),
        (format!("team_id={team}"), 4),
    ] {
        let (status, report) = app
            .call("GET", &format!("{}&{filter}", url(0, 10)), None)
            .await;
        assert_eq!(status, 200, "{report}");
        assert_eq!(report["totals"]["requests"], requests, "{filter}");
    }
}

#[actix_web::test]
async fn members_see_only_their_teams_performance() {
    let mut app = test_app().await;
    app.admin().await;
    let team = create_team(&mut app, "Acme", &[]).await;
    let k = key(&mut app, team, "backend").await;
    log(&app, team, k, OK).await;
    app.login_as("someone@example.com", "member").await;
    let (_, report) = app.call("GET", &url(0, 10), None).await;
    assert_eq!(report["totals"]["requests"], 0);
    assert_eq!(report["by_deployment"], json!([]));
    let (status, _) = app
        .call("GET", &format!("{}&team_id={team}", url(0, 10)), None)
        .await;
    assert_eq!(status, 404);
}

#[actix_web::test]
async fn the_bucket_follows_the_window() {
    let mut app = test_app().await;
    app.admin().await;
    for (seconds, bucket) in [(300, 1), (900, 5), (3600, 15), (86_400, 300)] {
        let (_, report) = app.call("GET", &url(0, seconds), None).await;
        assert_eq!(report["bucket_seconds"], bucket, "{seconds} s");
        let n = report["buckets"].as_array().unwrap().len() as i64;
        assert_eq!(n, seconds / bucket);
    }
    let (_, report) = app.call("GET", "/api/usage/performance", None).await;
    assert_eq!(report["bucket_seconds"], 15, "the last hour by default");
    for (from, to) in [(0, 86_401), (10, 10), (10, 0)] {
        assert_eq!(app.call("GET", &url(from, to), None).await.0, 400);
    }
}

#[actix_web::test]
async fn the_log_filters_by_deployment() {
    let mut app = test_app().await;
    app.admin().await;
    let team = create_team(&mut app, "Acme", &[]).await;
    let k = key(&mut app, team, "backend").await;
    for model_id in [Some(1), Some(1), Some(2), None] {
        log(&app, team, k, Request { model_id, ..OK }).await;
    }
    for (filter, total) in [
        ("model_id=1", 2),
        ("model_id=1,2", 3),
        ("exclude_model_id=1", 2),
        ("model_id=1&per_page=1", 2),
    ] {
        let (status, logs) = app.call("GET", &format!("/api/logs?{filter}"), None).await;
        assert_eq!(status, 200, "{logs}");
        assert_eq!(logs["total"], total, "{filter}");
    }
}
