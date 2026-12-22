//! How the providers perform, down to the second: latency, time to first
//! token, throughput and concurrency. Unlike the spend reports it reads the
//! request log, so it covers a day at most.
//!
//! A log line is written when its request ends, and says how long it took:
//! that is when it started, so concurrency is counted by overlapping the
//! requests instead of sampling them. The other side of it is that a request
//! still running is not in any figure yet.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::db::DbPool;
use crate::error::{AppError, AppResult};
use crate::models::list::List;
use crate::models::user::User;
use crate::services::access::team_access;
use crate::services::usage::{among, bind_scope, labelled, not_among, Scope};

const MAX_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;
/// The most points a chart gets.
const MAX_BUCKETS: i64 = 300;
/// Bucket widths, in seconds: the narrowest that fits is used.
const WIDTHS: [i64; 11] = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900];
// ponytail: a request that outlives the window by more than this is missing
// from it; index the start time if requests ever run longer.
const TAIL_MINUTES: i64 = 15;
// ponytail: every request of the window is held in memory (some 100 bytes
// each); aggregate in SQL if days with more than this must be charted.
const MAX_REQUESTS: i64 = 500_000;

#[derive(Debug, Clone, Deserialize)]
pub struct PerformanceQuery {
    /// An hour before `to` when absent.
    pub from: Option<DateTime<Utc>>,
    /// Now when absent.
    pub to: Option<DateTime<Utc>>,
    /// Like the log, requests do not carry the person: a person filter
    /// matches none.
    #[serde(flatten)]
    pub scope: Scope,
    /// Deployments: the providers behind a model name.
    #[serde(default)]
    pub model_id: List<i64>,
    #[serde(default)]
    pub exclude_model_id: List<i64>,
}

/// Durations are null when no request has one.
#[derive(Debug, Serialize)]
pub struct Stats {
    /// Requests that ended here.
    pub requests: i64,
    pub failed_requests: i64,
    /// Of the successful ones, as the two below.
    pub latency_p50_ms: Option<i64>,
    pub latency_p95_ms: Option<i64>,
    pub ttft_p50_ms: Option<i64>,
    pub ttft_p95_ms: Option<i64>,
    /// How fast one request is written: the median.
    pub request_tokens_per_second: Option<f64>,
    /// Output tokens of every request together, when they were generated.
    pub tokens_per_second: f64,
    pub concurrency_avg: f64,
    pub concurrency_peak: i64,
}

#[derive(Debug, Serialize)]
pub struct Bucket {
    pub at: DateTime<Utc>,
    #[serde(flatten)]
    pub stats: Stats,
}

#[derive(Debug, Serialize)]
pub struct Deployment {
    pub model_id: Option<i64>,
    pub model_name: String,
    pub provider: String,
    /// `None` once the deployment is deleted.
    pub upstream_model: Option<String>,
    pub api_base: Option<String>,
    #[serde(flatten)]
    pub stats: Stats,
}

#[derive(Debug, Serialize)]
pub struct PerformanceReport {
    /// The window asked for, widened to whole buckets.
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub bucket_seconds: i64,
    pub totals: Stats,
    /// Every bucket, quiet ones included.
    pub buckets: Vec<Bucket>,
    /// Busiest first.
    pub by_deployment: Vec<Deployment>,
}

#[derive(Debug, sqlx::FromRow)]
struct Row {
    created_at: DateTime<Utc>,
    latency_ms: i64,
    ttft_ms: Option<i64>,
    status_code: i32,
    completion_tokens: i64,
    reasoning_tokens: i64,
    model_id: Option<i64>,
    model_name: String,
    provider: String,
}

impl Row {
    fn end(&self) -> i64 {
        self.created_at.timestamp_millis()
    }

    fn start(&self) -> i64 {
        self.end() - self.latency_ms.max(1)
    }

    /// When its tokens started to be generated: at the first one, unless it
    /// reasoned, which many providers do without streaming it; from the
    /// start when nobody saw the first one.
    fn generating(&self) -> i64 {
        match self.ttft_ms {
            Some(ttft) if self.reasoning_tokens == 0 => {
                (self.start() + ttft).clamp(self.start(), self.end() - 1)
            }
            _ => self.start(),
        }
    }

    fn tokens_per_ms(&self) -> f64 {
        self.completion_tokens as f64 / (self.end() - self.generating()) as f64
    }
}

/// `count` buckets of `width` ms from `start`.
#[derive(Debug, Clone, Copy)]
struct Grid {
    start: i64,
    width: i64,
    count: i64,
}

impl Grid {
    fn end(&self) -> i64 {
        self.start + self.width * self.count
    }

    fn at(&self, i: i64) -> i64 {
        self.start + self.width * i
    }

    /// Each bucket that `from..to` touches, with the ms it covers of it.
    fn overlaps(self, from: i64, to: i64) -> impl Iterator<Item = (usize, i64)> {
        let (from, to) = (from.max(self.start), to.min(self.end()));
        let buckets = if from < to {
            (from - self.start) / self.width..(to - 1 - self.start) / self.width + 1
        } else {
            0..0
        };
        buckets.map(move |i| {
            let covered = to.min(self.at(i + 1)) - from.max(self.at(i));
            (i as usize, covered)
        })
    }
}

#[derive(Debug, Default)]
struct Tally {
    requests: i64,
    failed: i64,
    latencies: Vec<i64>,
    ttfts: Vec<i64>,
    /// Tokens per second.
    speeds: Vec<f64>,
    tokens: f64,
    busy_ms: i64,
    peak: i64,
}

/// The nearest-rank percentile of sorted values.
fn percentile<T: Copy>(sorted: &[T], p: f64) -> Option<T> {
    let rank = (sorted.len() as f64 * p).ceil() as usize;
    sorted.get(rank.saturating_sub(1)).copied()
}

impl Tally {
    fn stats(mut self, elapsed_ms: i64) -> Stats {
        self.latencies.sort_unstable();
        self.ttfts.sort_unstable();
        self.speeds.sort_unstable_by(f64::total_cmp);
        let elapsed = elapsed_ms.max(1) as f64;
        Stats {
            requests: self.requests,
            failed_requests: self.failed,
            latency_p50_ms: percentile(&self.latencies, 0.5),
            latency_p95_ms: percentile(&self.latencies, 0.95),
            ttft_p50_ms: percentile(&self.ttfts, 0.5),
            ttft_p95_ms: percentile(&self.ttfts, 0.95),
            request_tokens_per_second: percentile(&self.speeds, 0.5),
            tokens_per_second: self.tokens * 1000.0 / elapsed,
            concurrency_avg: self.busy_ms as f64 / elapsed,
            concurrency_peak: self.peak,
        }
    }
}

/// The figures of `rows` in each bucket of `grid`. Rates are over the time
/// that has passed by `now`, so the bucket in course is not diluted.
fn measure(rows: &[&Row], grid: Grid, now: i64) -> Vec<Stats> {
    let mut tallies: Vec<Tally> = (0..grid.count).map(|_| Tally::default()).collect();
    let mut changes = Vec::with_capacity(rows.len() * 2);
    for row in rows {
        let (start, end) = (row.start(), row.end());
        changes.push((start, 1));
        changes.push((end, -1));
        for (i, ms) in grid.overlaps(start, end) {
            tallies[i].busy_ms += ms;
        }
        if row.completion_tokens > 0 {
            for (i, ms) in grid.overlaps(row.generating(), end) {
                tallies[i].tokens += row.tokens_per_ms() * ms as f64;
            }
        }
        if end < grid.start || end >= grid.end() {
            continue;
        }
        let tally = &mut tallies[((end - grid.start) / grid.width) as usize];
        tally.requests += 1;
        if row.status_code >= 400 {
            tally.failed += 1;
            continue;
        }
        tally.latencies.push(row.latency_ms);
        tally.ttfts.extend(row.ttft_ms);
        if row.completion_tokens > 0 {
            tally.speeds.push(row.tokens_per_ms() * 1000.0);
        }
    }

    // Ends sort before starts at the same instant: back to back is not two.
    changes.sort_unstable();
    let mut running = 0;
    let mut next = changes.into_iter().peekable();
    for (i, tally) in tallies.iter_mut().enumerate() {
        while let Some((_, change)) = next.next_if(|(at, _)| *at <= grid.at(i as i64)) {
            running += change;
        }
        tally.peak = running;
        while let Some((_, change)) = next.next_if(|(at, _)| *at < grid.at(i as i64 + 1)) {
            running += change;
            tally.peak = tally.peak.max(running);
        }
    }

    tallies
        .into_iter()
        .enumerate()
        .map(|(i, tally)| {
            let (from, to) = (grid.at(i as i64), grid.at(i as i64 + 1));
            tally.stats(if now > from {
                to.min(now) - from
            } else {
                to - from
            })
        })
        .collect()
}

fn time(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ms).unwrap_or_default()
}

/// The buckets for `from..to` (ms): aligned to their width, so that the same
/// second falls in the same bucket whatever the window.
fn grid(from: i64, to: i64) -> Grid {
    let width = WIDTHS
        .iter()
        .map(|seconds| seconds * 1000)
        .find(|width| to - from <= width * MAX_BUCKETS)
        .unwrap_or(WIDTHS[WIDTHS.len() - 1] * 1000);
    let start = from.div_euclid(width) * width;
    let count = (to - start + width - 1) / width;
    Grid {
        start,
        width,
        count,
    }
}

pub async fn report(
    pool: &DbPool,
    user: &User,
    query: &PerformanceQuery,
) -> AppResult<PerformanceReport> {
    let scope = &query.scope;
    for team_id in scope.team_id.0.iter().chain(&scope.exclude_team_id.0) {
        team_access(pool, user, *team_id).await?;
    }
    let now = Utc::now();
    let to = query.to.unwrap_or(now);
    let from = query.from.unwrap_or(to - Duration::hours(1));
    let window = (to - from).num_milliseconds();
    if window < 1 {
        return Err(AppError::Validation("`from` must be before `to`".into()));
    }
    if window > MAX_WINDOW_MS {
        return Err(AppError::Validation(
            "a performance report covers at most 24 hours".into(),
        ));
    }
    let grid = grid(from.timestamp_millis(), to.timestamp_millis());

    let sql = format!(
        "SELECT l.created_at, l.latency_ms, l.ttft_ms, l.status_code, l.completion_tokens,
                l.reasoning_tokens, l.model_id, l.model_name, l.provider
         FROM request_logs l
         WHERE l.created_at >= $1 AND l.created_at < $2
           AND ($3 OR l.user_id = $4
                OR l.team_id IN (SELECT team_id FROM team_members WHERE user_id = $4))
           AND {} AND {} AND {} AND {} AND {} AND {} AND {} AND {} AND {} AND {}
           AND $8 IS NULL AND $13 IS NULL
         LIMIT $17",
        among("l.team_id", 5, true),
        among("l.key_id", 6, true),
        among("l.model_name", 7, false),
        labelled("l.key_id", 9, true),
        not_among("l.team_id", 10, true),
        not_among("l.key_id", 11, true),
        not_among("l.model_name", 12, false),
        labelled("l.key_id", 14, false),
        among("l.model_id", 15, true),
        not_among("l.model_id", 16, true),
    );
    let rows = bind_scope!(
        sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(sql))
            .bind(time(grid.start))
            .bind(time(grid.end()) + Duration::minutes(TAIL_MINUTES))
            .bind(user.is_admin())
            .bind(user.id),
        scope
    )
    .bind(query.model_id.json())
    .bind(query.exclude_model_id.json())
    .bind(MAX_REQUESTS + 1)
    .fetch_all(pool)
    .await?;
    if rows.len() as i64 > MAX_REQUESTS {
        return Err(AppError::Validation(format!(
            "more than {MAX_REQUESTS} requests in this window: narrow it or filter it"
        )));
    }
    let deployments: HashMap<i64, (String, Option<String>)> =
        sqlx::query_as::<_, (i64, String, Option<String>)>(
            "SELECT CAST(id AS BIGINT), upstream_model, api_base FROM models",
        )
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(|(id, upstream_model, api_base)| (id, (upstream_model, api_base)))
        .collect();

    // Sorting up to a million timestamps is not for the async threads.
    tokio::task::spawn_blocking(move || {
        summarize(&rows, grid, now.timestamp_millis(), &deployments)
    })
    .await
    .map_err(|e| AppError::Internal(format!("the performance report failed: {e}")))
}

fn summarize(
    rows: &[Row],
    grid: Grid,
    now: i64,
    deployments: &HashMap<i64, (String, Option<String>)>,
) -> PerformanceReport {
    let whole = Grid {
        width: grid.width * grid.count,
        count: 1,
        ..grid
    };
    let total = |rows: &[&Row]| measure(rows, whole, now).remove(0);
    let rows: Vec<&Row> = rows.iter().filter(|r| r.start() < grid.end()).collect();

    let mut groups: HashMap<(Option<i64>, &str), Vec<&Row>> = HashMap::new();
    for row in &rows {
        groups
            .entry((row.model_id, row.model_name.as_str()))
            .or_default()
            .push(row);
    }
    let mut by_deployment: Vec<Deployment> = groups
        .into_iter()
        .map(|((model_id, model_name), rows)| {
            let (upstream_model, api_base) = model_id
                .and_then(|id| deployments.get(&id))
                .map(|(model, base)| (Some(model.clone()), base.clone()))
                .unwrap_or_default();
            Deployment {
                model_id,
                model_name: model_name.to_string(),
                provider: rows[0].provider.clone(),
                upstream_model,
                api_base,
                stats: total(&rows),
            }
        })
        .collect();
    by_deployment.sort_by(|a, b| {
        (b.stats.requests, &a.model_name, a.model_id).cmp(&(
            a.stats.requests,
            &b.model_name,
            b.model_id,
        ))
    });

    PerformanceReport {
        from: time(grid.start),
        to: time(grid.end()),
        bucket_seconds: grid.width / 1000,
        totals: total(&rows),
        buckets: measure(&rows, grid, now)
            .into_iter()
            .enumerate()
            .map(|(i, stats)| Bucket {
                at: time(grid.at(i as i64)),
                stats,
            })
            .collect(),
        by_deployment,
    }
}
