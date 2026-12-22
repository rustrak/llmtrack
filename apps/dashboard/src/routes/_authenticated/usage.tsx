import {
  Button,
  ExportIcon,
  Menu,
  PayloadIcon,
  RefreshIcon,
  SegmentedControl,
  SegmentedItem,
  Tab,
  TabList,
  Tabs,
} from '@rustrak/ui';
import {
  createFileRoute,
  Link,
  useNavigate,
  useRouter,
} from '@tanstack/react-router';
import { type ReactNode, useState } from 'react';
import { useFormatter, useTranslations } from 'use-intl';
import { listKeys } from '@/features/key/api/queries';
import { listLabels } from '@/features/label/api/queries';
import { listModels } from '@/features/model/api/queries';
import { listPeople, listTeams } from '@/features/team/api/queries';
import { getPerformance, getUsage } from '@/features/usage/api/queries';
import { usageCsv } from '@/features/usage/model/csv';
import {
  dayPeriod,
  PERFORMANCE_FILTERS,
  type PeriodParams,
  parsePeriod,
  resolvePeriod,
} from '@/features/usage/model/performance';
import {
  RANGE_PRESETS,
  type RangePreset,
  resolveRange,
} from '@/features/usage/model/range';
import {
  availableGroups,
  avgLatency,
  bucketRange,
  bucketTotals,
  defaultGranularity,
  delta,
  effectiveGroup,
  errorRate,
  GROUPS,
  type Granularity,
  type Group,
  type GroupBy,
  groupTotals,
  METRICS,
  type Metric,
  metricOf,
  narrowTo,
  OTHER,
  stack,
  tokenParts,
  USAGE_FILTERS,
} from '@/features/usage/model/series';
import {
  PerformanceView,
  PeriodPicker,
} from '@/features/usage/ui/components/performance-view';
import { ReportPanel } from '@/features/usage/ui/components/report-panel';
import {
  ChartCard,
  KpiTile,
  Lines,
  OTHER_COLOR,
  SERIES_COLORS,
  StackedBars,
  useBucketLabel,
} from '@/features/usage/ui/components/usage-charts';
import { UsageRanking } from '@/features/usage/ui/components/usage-ranking';
import { useLatency } from '@/features/usage/ui/components/use-latency';
import { unwrap } from '@/shared/api/http';
import { translator } from '@/shared/i18n/intl';
import type { FilterField } from '@/shared/lib/filter-menu';
import {
  type FilterParams,
  filterParams,
  filterQuery,
  onlyValue,
  readFilter,
} from '@/shared/lib/filters';
import { MAX_PAGE_SIZE } from '@/shared/lib/list-params';
import { FilterBar } from '@/shared/ui/components/filter-bar';
import { Page } from '@/shared/ui/components/page';
import { PeriodMenu } from '@/shared/ui/components/period-menu';
import { useMoney } from '@/shared/ui/hooks/use-money';
import {
  KeysIcon,
  LabelsIcon,
  ModelsIcon,
  PeopleIcon,
  RequestLogsIcon,
  TeamsIcon,
  UsageIcon,
} from '@/shared/ui/icons';

type FilterName = keyof typeof USAGE_FILTERS | keyof typeof PERFORMANCE_FILTERS;

const PERFORMANCE = 'performance';

/**
 * Each filter is a list, kept (`team=3,8`) or left out (`exclude_key=17`).
 * `person` is someone of the one kept team, and only kept with it; `label`
 * keeps the keys carrying a label now. The performance view filters by
 * `deployment` too, and not by person, which requests do not carry.
 */
interface UsageSearch extends FilterParams<FilterName>, PeriodParams {
  /** Spend by day unless it says otherwise. */
  view?: typeof PERFORMANCE;
  range?: RangePreset;
  /** A custom range, both `yyyy-mm-dd`; wins over `range`. */
  from?: string;
  to?: string;
  group?: GroupBy;
  metric?: Metric;
}

/** The filters that pin one thing, which leaves nothing to split by it. */
const pinned = (search: UsageSearch) => ({
  team: onlyValue(search.team),
  key: onlyValue(search.key),
  model: onlyValue(search.model),
  person: onlyValue(search.person),
});

export const Route = createFileRoute('/_authenticated/usage')({
  validateSearch: (search: Record<string, unknown>): UsageSearch => {
    const text = (value: unknown) =>
      typeof value === 'string' && value ? value : undefined;
    const list = <N extends FilterName>(name: N) =>
      filterParams(name, readFilter(search, name, name !== 'model'));
    const from = text(search.from);
    const to = text(search.to);
    const team = list('team');
    return {
      view: search.view === PERFORMANCE ? PERFORMANCE : undefined,
      ...parsePeriod(search),
      range: RANGE_PRESETS.find((p) => p === search.range),
      ...(from && to ? { from, to } : {}),
      ...team,
      ...list('key'),
      ...list('model'),
      ...list('deployment'),
      ...(onlyValue(team.team) ? list('person') : {}),
      ...list('label'),
      group: GROUPS.find((g) => g === search.group),
      metric: METRICS.find((m) => m === search.metric),
    };
  },
  loaderDeps: ({ search }) => ({
    view: search.view,
    period: {
      window: search.window,
      since: search.since,
      until: search.until,
    },
    performanceFilters: filterQuery(search, PERFORMANCE_FILTERS),
    range: search.range,
    from: search.from,
    to: search.to,
    filters: filterQuery(search, USAGE_FILTERS),
    team: onlyValue(search.team),
    group: effectiveGroup(search.group, pinned(search)),
  }),
  loader: async ({ deps }) => {
    const period = resolvePeriod(deps.period);
    const performing = deps.view === PERFORMANCE;
    const [usage, performance, teams, keys, models, labels, people] =
      await Promise.all([
        performing
          ? null
          : getUsage({
              ...resolveRange(deps),
              ...deps.filters,
              group_by: deps.group,
            }),
        performing
          ? getPerformance({ ...period, ...deps.performanceFilters })
          : null,
        listTeams({ per_page: MAX_PAGE_SIZE }),
        // ponytail: the first 200 keys and models as filter options.
        listKeys({ per_page: MAX_PAGE_SIZE }),
        listModels({ per_page: MAX_PAGE_SIZE }),
        listLabels({ per_page: MAX_PAGE_SIZE }),
        // People only mean something inside one team.
        deps.team
          ? listPeople({ team_id: Number(deps.team), per_page: MAX_PAGE_SIZE })
          : null,
      ]);
    return {
      usage: usage && unwrap(usage),
      // Not unwrapped: a refusal leaves the filters up, to narrow it.
      performance,
      period,
      teams: unwrap(teams).data,
      keys: unwrap(keys).data,
      models: [...new Set(unwrap(models).data.map((m) => m.name))],
      deployments: unwrap(models).data,
      labels: unwrap(labels).data,
      people: people ? unwrap(people).data : [],
    };
  },
  head: () => ({ meta: [{ title: translator('usage')('meta.title') }] }),
  component: UsagePage,
});

type Usage = NonNullable<ReturnType<typeof Route.useLoaderData>['usage']>;
type Set = (patch: Partial<UsageSearch>) => void;

function UsagePage() {
  const { usage, performance } = Route.useLoaderData();
  if (performance) return <PerformancePage performance={performance} />;
  return usage && <SpendPage usage={usage} />;
}

/** Spend by day, and how the requests are going: two reads of one scope. */
function ViewTabs() {
  const t = useTranslations('usage');
  const { view } = Route.useSearch();
  const navigate = useNavigate({ from: Route.fullPath });
  return (
    <Tabs
      value={view ?? 'spend'}
      onValueChange={(value) =>
        navigate({
          search: (prev) => ({
            ...prev,
            view: value === PERFORMANCE ? PERFORMANCE : undefined,
          }),
        })
      }
    >
      <TabList aria-label={t('view.label')}>
        <Tab value="spend">{t('view.spend')}</Tab>
        <Tab value={PERFORMANCE}>{t('view.performance')}</Tab>
      </TabList>
    </Tabs>
  );
}

function PerformancePage({
  performance,
}: {
  performance: NonNullable<
    ReturnType<typeof Route.useLoaderData>['performance']
  >;
}) {
  const t = useTranslations('usage');
  const { period } = Route.useLoaderData();
  const search = Route.useSearch();
  const router = useRouter();
  const navigate = useNavigate({ from: Route.fullPath });
  const set: Set = (patch) =>
    navigate({ search: (prev) => ({ ...prev, ...patch }) });
  return (
    <Page
      title={t('title')}
      description={t('subtitle')}
      tabs={<ViewTabs />}
      actions={
        <>
          {/* A window ends now; an exact period has nothing new to show. */}
          {!(search.since && search.until) && (
            <Button
              variant="ghost"
              size="sm"
              icon={RefreshIcon}
              onClick={() => router.invalidate()}
            >
              {t('performance.refresh')}
            </Button>
          )}
          <Link
            to="/logs"
            search={{
              window: '24h',
              ...period,
              ...filterQuery(search, PERFORMANCE_FILTERS),
            }}
            className="flex h-control-sm items-center gap-1.5 rounded-md px-2 text-control text-fg-subtle transition-[background-color,color] duration-fast hover:bg-surface-hover hover:text-fg"
          >
            <RequestLogsIcon size="md" />
            {t('performance.seeLogs')}
          </Link>
        </>
      }
    >
      <Filters
        names={Object.keys(PERFORMANCE_FILTERS) as FilterName[]}
        set={set}
        period={
          <PeriodPicker
            period={search}
            shown={{ since: period.from, until: period.to }}
            onChange={({ window, since, until }) =>
              set({ window, since, until })
            }
          />
        }
      >
        <PerformanceView
          result={performance}
          onZoom={set}
          onPick={({ model_id }) =>
            model_id !== null && set({ deployment: model_id })
          }
        />
      </Filters>
    </Page>
  );
}

function SpendPage({ usage }: { usage: Usage }) {
  const t = useTranslations('usage');
  const { teams, keys, people, labels } = Route.useLoaderData();
  const search = Route.useSearch();
  const navigate = useNavigate({ from: Route.fullPath });
  // Undefined once the filters leave nothing to split by.
  const group = effectiveGroup(search.group, pinned(search)) as
    | GroupBy
    | undefined;
  const metric = search.metric ?? 'spend';
  // Bars per day up to a month, per week up to four, per month beyond.
  const granularity = defaultGranularity(usage.from, usage.to);
  const bucketLabel = useBucketLabel(granularity);
  const set: Set = (patch) =>
    navigate({ search: (prev) => ({ ...prev, ...patch }) });
  const groupNames = useGroupNames();
  const nameOf = (g: Pick<Group, 'key' | 'label'>) => {
    if (g.label) return g.label;
    if (group === 'team' && g.key.startsWith('user:'))
      return t('personalOf', { name: g.label ?? g.key.slice(5) });
    if (group === 'team') return t('deletedTeam', { id: g.key });
    if (group === 'key') return t('deletedKey', { id: g.key });
    if (group === 'person')
      return g.key ? t('deletedPerson', { id: g.key }) : t('noPerson');
    return g.key;
  };
  // A day opens on its hours; anything wider narrows the range to it.
  const select = (from: string, to: string) =>
    set(
      from === to && granularity === 'day'
        ? { view: PERFORMANCE, window: undefined, ...dayPeriod(from) }
        : bucketRange(from, to, granularity, usage),
    );
  const pick = (g: Group) => {
    const next = group && narrowTo(group, g.key);
    if (!next) return;
    if ('filter' in next) {
      const [name, value] = Object.entries(next.filter)[0];
      set(
        filterParams(name as FilterName, {
          values: [String(value)],
          exclude: false,
        }),
      );
    } else navigate({ to: '/logs', search: { window: 'all', ...next.logs } });
  };
  const [reporting, setReporting] = useState(false);
  const { date } = useMoney();
  const teamName = teams.find(
    (x) => String(x.id) === onlyValue(search.team),
  )?.name;
  const named =
    (rows: readonly { id: number; name: string }[]) => (value: string) =>
      rows.find((x) => String(x.id) === value)?.name ?? `#${value}`;
  /** `Team: Acme, Beta`, or `Key: all but Old` for what is left out. */
  const scopeOf = (
    name: FilterName,
    label: string,
    nameOf: (value: string) => string,
  ) => {
    const { values, exclude } = readFilter(search, name);
    if (values.length === 0) return [];
    const list = values.map(nameOf).join(', ');
    return [
      exclude
        ? t('report.excluded', { filter: label, values: list })
        : `${label}: ${list}`,
    ];
  };
  const scope = {
    from: usage.from,
    to: usage.to,
    ...filterQuery(search, USAGE_FILTERS),
  };
  const scopeLabels = [
    `${date(usage.from)} – ${date(usage.to)}`,
    ...scopeOf('team', t('team'), named(teams)),
    ...scopeOf('key', t('key'), named(keys)),
    ...scopeOf('model', t('model'), (m) => m),
    ...scopeOf('person', t('group.person'), named(people)),
    ...scopeOf('label', t('label'), named(labels)),
  ];
  if (scopeLabels.length === 1) scopeLabels.push(t('report.allUsage'));
  const download = () => {
    const blob = new Blob([usageCsv(usage, t('personal'))], {
      type: 'text/csv',
    });
    const link = document.createElement('a');
    link.href = URL.createObjectURL(blob);
    link.download = `llmtrack-usage-${usage.from}-${usage.to}.csv`;
    link.click();
    URL.revokeObjectURL(link.href);
  };

  return (
    <Page
      title={t('title')}
      description={t('subtitle')}
      tabs={<ViewTabs />}
      actions={
        <Menu
          align="end"
          trigger={
            <Button icon={ExportIcon} menu>
              {t('export')}
            </Button>
          }
          actions={[
            {
              id: 'report',
              label: t('exportReport'),
              icon: UsageIcon,
              onSelect: () => setReporting(true),
            },
            {
              id: 'csv',
              label: t('exportCsv'),
              icon: PayloadIcon,
              onSelect: download,
            },
          ]}
        />
      }
    >
      <ReportPanel
        // Fresh choices whenever the filters change under it.
        key={JSON.stringify(scope)}
        open={reporting}
        onOpenChange={setReporting}
        teamName={teamName}
        scopeLabel={scopeLabels.join(' · ')}
        scope={scope}
      />
      <SpendFilters usage={usage} bucketLabel={bucketLabel} set={set}>
        <KpiRow usage={usage} />
        <MainChart
          usage={usage}
          group={group}
          metric={metric}
          granularity={granularity}
          bucketLabel={bucketLabel}
          set={set}
          nameOf={nameOf}
          onSelect={select}
        />
        <p className="-mt-2 text-fg-subtle text-meta">{t('chart.hint')}</p>
        <DetailCharts
          onSelect={select}
          usage={usage}
          granularity={granularity}
          bucketLabel={bucketLabel}
        />
        {group && (
          <section className="flex flex-col gap-3">
            <h2 className="text-section text-fg">
              {t('ranking', { group: groupNames[group] })}
            </h2>
            <UsageRanking
              groups={groupTotals(usage.series, metric)}
              metric={metric}
              groupLabel={groupNames[group]}
              nameOf={nameOf}
              onPick={pick}
              empty={t('table.empty')}
            />
          </section>
        )}
      </SpendFilters>
    </Page>
  );
}

function useGroupNames(): Record<GroupBy, string> {
  const t = useTranslations('usage');
  return {
    model: t('group.model'),
    team: t('group.team'),
    key: t('group.key'),
    person: t('group.person'),
    end_user: t('group.end_user'),
    tag: t('group.tag'),
  };
}

/** The range and the filters, around everything they change. */
function SpendFilters({
  usage,
  bucketLabel,
  set,
  children,
}: {
  children: ReactNode;
  usage: Usage;
  bucketLabel: (bucket: string) => string;
  set: Set;
}) {
  const t = useTranslations('usage');
  const search = Route.useSearch();
  const rangeLabels: Record<RangePreset, string> = {
    '7d': t('range.days7'),
    '30d': t('range.days30'),
    '90d': t('range.days90'),
    month: t('range.month'),
    'last-month': t('range.lastMonth'),
  };
  return (
    <Filters
      names={Object.keys(USAGE_FILTERS) as FilterName[]}
      set={set}
      trailing={t('kpi.comparedWith', {
        from: bucketLabel(previousFrom(usage.from, usage.to)),
        to: bucketLabel(previousTo(usage.from)),
      })}
      period={
        <PeriodMenu
          label={t('dateRange')}
          value={
            search.from === undefined ? (search.range ?? '30d') : undefined
          }
          options={RANGE_PRESETS.map((value) => ({
            value,
            label: rangeLabels[value],
          }))}
          onSelect={(range) => set({ range, from: undefined, to: undefined })}
          custom={{
            type: 'days',
            label: `${bucketLabel(usage.from)} – ${bucketLabel(usage.to)}`,
            from: usage.from,
            to: usage.to,
            onApply: (from, to) => set({ from, to }),
          }}
        />
      }
    >
      {children}
    </Filters>
  );
}

/** The filters `names` that a view takes, around its content. */
function Filters({
  names,
  set,
  period,
  children,
  trailing,
}: {
  names: FilterName[];
  set: Set;
  period: ReactNode;
  children: ReactNode;
  trailing?: ReactNode;
}) {
  const t = useTranslations('usage');
  const { teams, keys, models, deployments, labels, people } =
    Route.useLoaderData();
  const search = Route.useSearch();
  const options = (rows: readonly { id: number; name: string }[]) =>
    rows.map((x) => ({ value: String(x.id), label: x.name }));
  // Another team's people do not carry over.
  const resetPerson = { person: undefined, exclude_person: undefined };
  const teamFilter = readFilter(search, 'team');
  // The keys of the kept teams; a left-out team does not hide its keys.
  const teamKeys = keys.filter(
    (k) =>
      teamFilter.exclude ||
      teamFilter.values.length === 0 ||
      teamFilter.values.includes(String(k.team_id)),
  );
  const deploymentOptions = deployments.map((m) => ({
    value: String(m.id),
    label: `${m.name} · ${m.upstream_model} #${m.id}`,
  }));
  const modelOptions = models.map((name) => ({ value: name, label: name }));
  const field = (
    key: FilterName,
    label: string,
    icon: FilterField['icon'],
    options: { value: string; label: string }[],
  ): FilterField => ({
    key,
    label,
    icon,
    options,
    exclude: true,
  });
  const fields = [
    field('team', t('team'), TeamsIcon, options(teams)),
    field('key', t('key'), KeysIcon, options(teamKeys)),
    field('model', t('model'), ModelsIcon, modelOptions),
    ...(onlyValue(search.team)
      ? [field('person', t('person'), PeopleIcon, options(people))]
      : []),
    field('label', t('label'), LabelsIcon, options(labels)),
    field(
      'deployment',
      t('performance.deployment'),
      ModelsIcon,
      deploymentOptions,
    ),
  ].filter((f) => names.includes(f.key as FilterName));
  return (
    <div className="flex flex-col gap-5">
      <FilterBar
        searches={false}
        placeholder={t('filterPlaceholder')}
        search={search}
        fields={fields}
        trailing={trailing}
        onChange={(patch) => {
          // The bar hands back every filter, a filter only its own.
          const teamChanged = (['team', 'exclude_team'] as const).some(
            (name) => name in patch && patch[name] !== search[name],
          );
          set({ ...patch, ...(teamChanged ? resetPerson : {}) });
        }}
      >
        {period}
      </FilterBar>
      {children}
    </div>
  );
}

/** The headline numbers, each against the previous period, with its trend. */
function KpiRow({ usage }: { usage: Usage }) {
  const t = useTranslations('usage');
  const money = useMoney();
  const format = useFormatter();
  const latency = useLatency();
  const { totals, previous } = usage;
  type T = typeof totals;
  const tokens = (x: T) => x.prompt_tokens + x.completion_tokens;
  const costPer1k = (x: T) =>
    x.requests > 0 ? (x.cost_usd / x.requests) * 1000 : 0;
  const latencyOf = (x: T) => avgLatency(x) ?? 0;
  const days = bucketTotals(usage.daily, 'day');
  const spark = (pick: (x: T) => number) => days.map((d) => pick(d.totals));
  const tile = (
    label: string,
    pick: (x: T) => number,
    show: (value: number) => string,
  ) => (
    <KpiTile
      label={label}
      value={show(pick(totals))}
      change={totals.requests > 0 ? delta(pick(totals), pick(previous)) : null}
      spark={spark(pick)}
    />
  );
  return (
    <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3 2xl:grid-cols-6">
      {tile(t('spend'), (x) => x.cost_usd, money.usd)}
      {tile(t('requests'), (x) => x.requests, money.compact)}
      {tile(t('errorRate'), errorRate, (v) => format.number(v, 'percent'))}
      {tile(t('tokens'), tokens, money.compact)}
      {tile(t('avgLatency'), latencyOf, (v) =>
        totals.requests > 0 ? latency(v) : '—',
      )}
      {tile(t('costPer1k'), costPer1k, money.usd)}
    </div>
  );
}

/**
 * The chosen measure over time, split by the chosen grouping: the filters
 * decide what is counted, the split only how it is coloured.
 */
function MainChart({
  usage,
  group,
  metric,
  granularity,
  bucketLabel,
  set,
  nameOf,
  onSelect,
}: {
  usage: Usage;
  group: GroupBy | undefined;
  metric: Metric;
  granularity: Granularity;
  bucketLabel: (bucket: string) => string;
  set: Set;
  nameOf: (g: Pick<Group, 'key' | 'label'>) => string;
  onSelect: (from: string, to: string) => void;
}) {
  const t = useTranslations('usage');
  const money = useMoney();
  const groupNames = useGroupNames();
  const search = Route.useSearch();
  const groups = availableGroups(pinned(search));
  const format = (v: number) =>
    metric === 'spend' ? money.usd(v) : money.compact(v);
  const stacked = stack(usage, metric, granularity);
  const series = group
    ? [
        ...stacked.keys.map((k, i) => ({
          key: k.key,
          label: nameOf(k),
          color: SERIES_COLORS[i],
        })),
        ...(stacked.hasOther
          ? [{ key: OTHER, label: t('chart.other'), color: OTHER_COLOR }]
          : []),
      ]
    : [{ key: 'value', label: t(`metric.${metric}`), color: SERIES_COLORS[0] }];
  const rows = group
    ? stacked.rows
    : bucketTotals(usage.daily, granularity).map((b) => ({
        bucket: b.bucket,
        value: metricOf(b.totals, metric),
      }));
  const empty = usage.totals.requests === 0;

  return (
    <ChartCard
      title={
        group
          ? t('chartTitle', {
              metric: t(`metric.${metric}`),
              group: groupNames[group],
            })
          : t(`metric.${metric}`)
      }
      actions={
        <SegmentedControl
          aria-label={t('chart.metric')}
          value={metric}
          onValueChange={(value) =>
            set({ metric: METRICS.find((m) => m === value) })
          }
        >
          {METRICS.map((value) => (
            <SegmentedItem key={value} value={value}>
              {t(`metric.${value}`)}
            </SegmentedItem>
          ))}
        </SegmentedControl>
      }
    >
      {group && groups.length > 1 && (
        <div className="-mt-1 flex flex-wrap items-center gap-2">
          <span className="text-fg-subtle text-meta">{t('splitBy')}</span>
          <SegmentedControl
            aria-label={t('splitBy')}
            value={group}
            onValueChange={(value) =>
              set({ group: groups.find((g) => g === value) })
            }
          >
            {groups.map((value) => (
              <SegmentedItem key={value} value={value} className="capitalize">
                {groupNames[value]}
              </SegmentedItem>
            ))}
          </SegmentedControl>
        </div>
      )}
      {empty || series.length === 0 ? (
        <p className="flex h-72 items-center justify-center text-fg-subtle text-meta">
          {t('table.empty')}
        </p>
      ) : (
        <StackedBars
          rows={rows}
          series={series}
          format={format}
          bucketLabel={bucketLabel}
          onSelect={onSelect}
        />
      )}
    </ChartCard>
  );
}

/** Requests and errors, tokens by type, latency: each on its own axis. */
function DetailCharts({
  usage,
  granularity,
  bucketLabel,
  onSelect,
}: {
  onSelect: (from: string, to: string) => void;
  usage: Usage;
  granularity: Granularity;
  bucketLabel: (bucket: string) => string;
}) {
  const t = useTranslations('usage');
  const money = useMoney();
  const latency = useLatency();
  const buckets = bucketTotals(usage.daily, granularity);
  return (
    <div className="grid gap-4 lg:grid-cols-3">
      <ChartCard title={t('chart.requests')}>
        <StackedBars
          height={224}
          rows={buckets.map((b) => ({
            bucket: b.bucket,
            ok: b.totals.requests - b.totals.failed_requests,
            failed: b.totals.failed_requests,
          }))}
          series={[
            { key: 'ok', label: t('chart.ok'), color: 'var(--chart-1)' },
            {
              key: 'failed',
              label: t('chart.failed'),
              color: 'var(--sev-error)',
            },
          ]}
          format={(v) => money.compact(v)}
          bucketLabel={bucketLabel}
          onSelect={onSelect}
        />
      </ChartCard>
      <ChartCard title={t('chart.tokens')}>
        <StackedBars
          height={224}
          rows={buckets.map((b) => ({
            bucket: b.bucket,
            ...tokenParts(b.totals),
          }))}
          series={(['input', 'cached', 'output', 'reasoning'] as const).map(
            (key, i) => ({
              key,
              label: t(`chart.${key}`),
              color: SERIES_COLORS[i],
            }),
          )}
          format={(v) => money.compact(v)}
          bucketLabel={bucketLabel}
          onSelect={onSelect}
        />
      </ChartCard>
      <ChartCard title={t('chart.latency')}>
        <Lines
          rows={buckets.map((b) => ({
            bucket: b.bucket,
            value: avgLatency(b.totals),
          }))}
          series={[
            {
              key: 'value',
              label: t('avgLatency'),
              color: SERIES_COLORS[0],
            },
          ]}
          format={latency}
          bucketLabel={bucketLabel}
          onSelect={onSelect}
        />
      </ChartCard>
    </div>
  );
}

const DAY_MS = 24 * 60 * 60 * 1000;
const iso = (ms: number) => new Date(ms).toISOString().slice(0, 10);
/** The first day of the equal window before `from`–`to`, as the server takes it. */
const previousFrom = (from: string, to: string) =>
  iso(2 * Date.parse(from) - Date.parse(to) - DAY_MS);
const previousTo = (from: string) => iso(Date.parse(from) - DAY_MS);
