use actix_web::http::header::{ACCEPT_LANGUAGE, CONTENT_DISPOSITION};
use actix_web::{web, HttpRequest, HttpResponse};

use crate::app::AppState;
use crate::auth::CurrentUser;
use crate::error::AppResult;
use crate::models::list::ListQuery;
use crate::services::bodies;
use crate::services::performance::{self, PerformanceQuery};
use crate::services::report::{self, ExportQuery};
use crate::services::usage::{self, LogQuery, UsageQuery};

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.route("/api/usage", web::get().to(report))
        .route("/api/usage/export", web::get().to(export))
        .route("/api/usage/performance", web::get().to(performance))
        .route("/api/logs", web::get().to(logs))
        .route("/api/logs/export", web::get().to(export_bodies))
        .route("/api/logs/{request_id}/body", web::get().to(body));
}

/// What a key that keeps bodies kept of one request.
pub(crate) async fn body(
    state: web::Data<AppState>,
    CurrentUser(user): CurrentUser,
    request_id: web::Path<String>,
) -> AppResult<HttpResponse> {
    let body = bodies::get(&state.pool, &user, &request_id).await?;
    Ok(HttpResponse::Ok().json(body))
}

/// The stored bodies behind the filtered logs, as JSON Lines.
async fn export_bodies(
    state: web::Data<AppState>,
    CurrentUser(user): CurrentUser,
    list: web::Query<ListQuery>,
    query: web::Query<LogQuery>,
    export: web::Query<bodies::ExportQuery>,
) -> AppResult<HttpResponse> {
    let lines = bodies::export(&state.pool, &user, &list, &query, export.format).await?;
    let name = match export.format {
        bodies::Format::Json => "logs",
        bodies::Format::Chat => "chat",
    };
    Ok(HttpResponse::Ok()
        .content_type("application/x-ndjson")
        .insert_header((
            CONTENT_DISPOSITION,
            format!(
                "attachment; filename=\"llmtrack-{name}-{}.jsonl\"",
                chrono::Utc::now().format("%Y-%m-%d")
            ),
        ))
        .streaming(lines))
}

pub(crate) async fn report(
    state: web::Data<AppState>,
    CurrentUser(user): CurrentUser,
    query: web::Query<UsageQuery>,
) -> AppResult<HttpResponse> {
    let body = usage::report(&state.pool, &user, &query).await?;
    Ok(HttpResponse::Ok().json(body))
}

/// Latency, first tokens, throughput and concurrency of at most a day.
async fn performance(
    state: web::Data<AppState>,
    CurrentUser(user): CurrentUser,
    query: web::Query<PerformanceQuery>,
) -> AppResult<HttpResponse> {
    let body = performance::report(&state.pool, &user, &query).await?;
    Ok(HttpResponse::Ok().json(body))
}

pub(crate) async fn logs(
    state: web::Data<AppState>,
    CurrentUser(user): CurrentUser,
    list: web::Query<ListQuery>,
    query: web::Query<LogQuery>,
) -> AppResult<HttpResponse> {
    let body = usage::logs(&state.pool, &user, &list, &query).await?;
    Ok(HttpResponse::Ok().json(body))
}

/// The report as a file to download: PDF or XLSX, in the reader's language
/// and currency.
async fn export(
    state: web::Data<AppState>,
    CurrentUser(user): CurrentUser,
    req: HttpRequest,
    query: web::Query<ExportQuery>,
) -> AppResult<HttpResponse> {
    let accept_language = req
        .headers()
        .get(ACCEPT_LANGUAGE)
        .and_then(|v| v.to_str().ok());
    let file = report::export(&state, &user, &query, accept_language).await?;
    Ok(HttpResponse::Ok()
        .content_type(file.content_type)
        .insert_header((
            CONTENT_DISPOSITION,
            format!("attachment; filename=\"{}\"", file.name),
        ))
        .body(file.bytes))
}
