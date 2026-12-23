import { createDataTableColumnHelper, DataTable } from '@rustrak/ui';
import { useMemo, useState } from 'react';
import { useFormatter, useTranslations } from 'use-intl';
import type { ApiError, Result } from '@/shared/api/http';
import type {
  Performance,
  PerformanceDeployment,
  PerformanceStats,
} from '@/shared/api/schemas';
import { DEFAULT_PAGE_SIZE, type ListParams } from '@/shared/lib/list-params';
import type { Period } from '@/shared/lib/period';
import { PeriodMenu } from '@/shared/ui/components/period-menu';
import { useListTable } from '@/shared/ui/hooks/use-list-table';
import { useMoney } from '@/shared/ui/hooks/use-money';
import {
  DEFAULT_WINDOW,
  MAX_MS,
  type PerformanceWindow,
  type PeriodParams,
  selectPeriod,
  WINDOWS,
} from '../../model/performance';
import {
  ChartCard,
  KpiTile,
  Lines,
  SERIES_COLORS,
  type Series,
  StackedBars,
} from './usage-charts';
import { useLatency } from './use-latency';

const _CUSTOM = 'custom';
const num = 'font-mono text-mono-sm tabular-nums';

/** The window until now or an exact period, to the second. */
export function PeriodPicker({
  period,
  shown,
  onChange,
}: {
  period: PeriodParams;
  /** The one on screen, where a custom one starts from. */
  shown: Period;
  onChange: (next: PeriodParams) => void;
}) {
  const t = useTranslations('usage');
  const exact = Boolean(period.since && period.until);
  const labels: Record<PerformanceWindow, string> = {
    '5m': t('window.m5'),
    '15m': t('window.m15'),
    '1h': t('window.h1'),
    '6h': t('window.h6'),
    '24h': t('window.h24'),
  };
  return (
    <PeriodMenu
      label={t('dateRange')}
      value={exact ? undefined : (period.window ?? DEFAULT_WINDOW)}
      options={WINDOWS.map((value) => ({ value, label: labels[value] }))}
      onSelect={(window) => onChange({ window })}
      custom={{ type: 'instants', shown, maxMs: MAX_MS, onApply: onChange }}
    />
  );
}

/** Seconds only matter while a bucket is shorter than a minute. */
function useClock(bucketSeconds: number) {
  const format = useFormatter();
  return (at: string) =>
    format.dateTime(
      new Date(at),
      bucketSeconds < 60 ? 'axisSecond' : 'axisMinute',
    );
}

/** Latency, first tokens, throughput and concurrency over the period. */
export function PerformanceView({
  result,
  onZoom,
  onPick,
}: {
  result: Result<Performance>;
  onZoom: (period: Period) => void;
  onPick: (deployment: PerformanceDeployment) => void;
}) {
  return result.success ? (
    <Report report={result.data} onZoom={onZoom} onPick={onPick} />
  ) : (
    <Refused error={result.error} />
  );
}

/** Such as too many requests to chart: the filters stay, to narrow it. */
function Refused({ error }: { error: ApiError }) {
  return (
    <p
      role="alert"
      className="flex h-72 items-center justify-center text-fg-subtle text-meta"
    >
      {error.message}
    </p>
  );
}

function Report({
  report,
  onZoom,
  onPick,
}: {
  report: Performance;
  onZoom: (period: Period) => void;
  onPick: (deployment: PerformanceDeployment) => void;
}) {
  const t = useTranslations('usage');
  const money = useMoney();
  const format = useFormatter();
  const latency = useLatency();
  const clock = useClock(report.bucket_seconds);
  const { totals, buckets } = report;
  const seconds = (Date.parse(report.to) - Date.parse(report.from)) / 1000;
  const decimal = (value: number) =>
    format.number(value, { maximumFractionDigits: value < 10 ? 2 : 0 });
  const speed = (value: number) =>
    t('performance.tokensPerSecond', { value: decimal(value) });
  const ms = (value: number | null) => (value === null ? '—' : latency(value));
  const p95 = (value: number | null) =>
    t('performance.p95', { value: ms(value) });
  const spark = (pick: (x: PerformanceStats) => number | null) =>
    buckets.map((b) => pick(b) ?? 0);
  const zoom = (from: string, to: string) => {
    const period = selectPeriod(from, to, report.bucket_seconds);
    if (period) onZoom(period);
  };
  const lines = (
    title: string,
    show: (value: number) => string,
    series: (Omit<Series, 'color'> & { key: keyof PerformanceStats })[],
  ) => (
    <ChartCard title={title}>
      <Lines
        rows={buckets.map((b) => ({
          bucket: b.at,
          ...Object.fromEntries(series.map((s) => [s.key, b[s.key]])),
        }))}
        series={series.map((s, i) => ({ ...s, color: SERIES_COLORS[i] }))}
        format={show}
        bucketLabel={clock}
        onSelect={zoom}
      />
    </ChartCard>
  );
  const median = t('performance.median');
  const slowest = t('performance.slowest');

  return (
    <>
      <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3 2xl:grid-cols-6">
        <KpiTile
          label={t('requests')}
          value={money.compact(totals.requests)}
          note={t('performance.perSecond', {
            value: decimal(totals.requests / seconds),
          })}
          spark={spark((x) => x.requests)}
        />
        <KpiTile
          label={t('errorRate')}
          value={format.number(
            totals.requests > 0 ? totals.failed_requests / totals.requests : 0,
            'percent',
          )}
          note={t('failed', { count: totals.failed_requests })}
          spark={spark((x) => x.failed_requests)}
        />
        <KpiTile
          label={t('performance.latency')}
          value={ms(totals.latency_p50_ms)}
          note={p95(totals.latency_p95_ms)}
          spark={spark((x) => x.latency_p50_ms)}
        />
        <KpiTile
          label={t('performance.ttft')}
          value={ms(totals.ttft_p50_ms)}
          note={p95(totals.ttft_p95_ms)}
          spark={spark((x) => x.ttft_p50_ms)}
        />
        <KpiTile
          label={t('performance.throughput')}
          value={speed(totals.tokens_per_second)}
          note={t('performance.perRequest', {
            value:
              totals.request_tokens_per_second === null
                ? '—'
                : decimal(totals.request_tokens_per_second),
          })}
          spark={spark((x) => x.tokens_per_second)}
        />
        <KpiTile
          label={t('performance.concurrency')}
          value={format.number(totals.concurrency_peak)}
          note={t('performance.average', {
            value: decimal(totals.concurrency_avg),
          })}
          spark={spark((x) => x.concurrency_peak)}
        />
      </div>
      <p className="text-fg-subtle text-meta">{t('performance.hint')}</p>
      <div className="grid gap-4 lg:grid-cols-2">
        {lines(t('performance.latency'), latency, [
          { key: 'latency_p50_ms', label: median },
          { key: 'latency_p95_ms', label: slowest },
        ])}
        {lines(t('performance.ttft'), latency, [
          { key: 'ttft_p50_ms', label: median },
          { key: 'ttft_p95_ms', label: slowest },
        ])}
        {lines(t('performance.throughput'), speed, [
          { key: 'tokens_per_second', label: t('performance.throughput') },
        ])}
        {lines(t('performance.requestSpeed'), speed, [
          {
            key: 'request_tokens_per_second',
            label: t('performance.requestSpeed'),
          },
        ])}
        {lines(t('performance.concurrency'), decimal, [
          { key: 'concurrency_peak', label: t('performance.peak') },
          { key: 'concurrency_avg', label: t('performance.mean') },
        ])}
        <ChartCard title={t('chart.requests')}>
          <StackedBars
            height={224}
            rows={buckets.map((b) => ({
              bucket: b.at,
              ok: b.requests - b.failed_requests,
              failed: b.failed_requests,
            }))}
            series={[
              { key: 'ok', label: t('chart.ok'), color: SERIES_COLORS[0] },
              {
                key: 'failed',
                label: t('chart.failed'),
                color: 'var(--sev-error)',
              },
            ]}
            format={money.compact}
            bucketLabel={clock}
            onSelect={zoom}
          />
        </ChartCard>
      </div>
      <section className="flex flex-col gap-3">
        <h2 className="text-section text-fg">
          {t('performance.byDeployment')}
        </h2>
        <Deployments
          rows={report.by_deployment}
          speed={speed}
          ms={ms}
          onPick={onPick}
        />
      </section>
    </>
  );
}

const column = createDataTableColumnHelper<PerformanceDeployment>();

/** The same figures for each provider behind the models, busiest first. */
function Deployments({
  rows,
  speed,
  ms,
  onPick,
}: {
  rows: PerformanceDeployment[];
  speed: (value: number) => string;
  ms: (value: number | null) => string;
  onPick: (deployment: PerformanceDeployment) => void;
}) {
  const t = useTranslations('usage');
  const money = useMoney();
  const format = useFormatter();
  const [params, setParams] = useState<ListParams>({});
  const size = params.per_page ?? DEFAULT_PAGE_SIZE;
  const start = ((params.page ?? 1) - 1) * size;

  const columns = useMemo(() => {
    const figure = (
      id: string,
      header: string,
      show: (row: PerformanceDeployment) => string,
    ) =>
      column.display({
        id,
        header,
        enableSorting: false,
        cell: ({ row }) => <span className={num}>{show(row.original)}</span>,
        meta: { label: header, width: 136, align: 'end', numeric: true },
      });
    return column.columns([
      column.display({
        id: 'name',
        header: t('performance.deployment'),
        enableSorting: false,
        enableHiding: false,
        cell: ({ row }) => {
          const { model_name, provider, upstream_model, api_base } =
            row.original;
          return (
            <div className="flex min-w-0 flex-col gap-0.5 py-1.5">
              <span className="truncate text-fg text-value">{model_name}</span>
              <span className="truncate font-mono text-fg-subtle text-mono-sm">
                {[provider, upstream_model, api_base]
                  .filter(Boolean)
                  .join(' · ')}
              </span>
            </div>
          );
        },
        meta: { label: t('performance.deployment') },
      }),
      figure('requests', t('table.requests'), (x) => money.compact(x.requests)),
      figure('errors', t('table.errors'), (x) =>
        format.number(
          x.requests > 0 ? x.failed_requests / x.requests : 0,
          'percent',
        ),
      ),
      figure('latency', t('performance.latency'), (x) => ms(x.latency_p50_ms)),
      figure('latency95', t('performance.latencyP95'), (x) =>
        ms(x.latency_p95_ms),
      ),
      figure('ttft', t('performance.ttftShort'), (x) => ms(x.ttft_p50_ms)),
      figure('throughput', t('performance.throughput'), (x) =>
        speed(x.tokens_per_second),
      ),
      figure('concurrency', t('performance.concurrency'), (x) =>
        format.number(x.concurrency_peak),
      ),
    ]);
  }, [t, money, format, speed, ms]);

  const table = useListTable({
    data: rows.slice(start, start + size),
    columns,
    total: rows.length,
    params,
    // Nothing sorts: the busiest go first.
    defaultSort: 'rank',
    onParams: (patch) => setParams((prev) => ({ ...prev, ...patch })),
    getRowId: (row) => `${row.model_id}:${row.model_name}`,
    storageKey: 'usage-deployments',
  });
  return (
    <DataTable
      table={table}
      className="min-h-0 flex-1"
      empty={{ title: t('table.empty') }}
      onRowClick={(row) => onPick(row.original)}
    />
  );
}
