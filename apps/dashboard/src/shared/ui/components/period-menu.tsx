import { Button, Input, Popover, SelectedIcon, TimeIcon } from '@rustrak/ui';
import { type FormEvent, useId, useState } from 'react';
import { useFormatter, useTranslations } from 'use-intl';
import {
  offsetOf,
  type Period,
  type PeriodProblem,
  toWallTime,
  typedPeriod,
} from '@/shared/lib/period';
import { cn } from '@/shared/lib/utils';

const HOUR_MS = 60 * 60 * 1000;

/** The exact period a page takes: whole days, or instants to the second. */
type Custom =
  | {
      type: 'days';
      from: string;
      to: string;
      /** How it reads on the button. */
      label: string;
      onApply: (from: string, to: string) => void;
    }
  | {
      type: 'instants';
      /** The one on screen, where a custom one starts from. */
      shown: Period;
      maxMs?: number;
      onApply: (period: Period) => void;
    };

/** The period on screen, behind one button: presets, or an exact one. */
export function PeriodMenu<V extends string>({
  label,
  value,
  options,
  onSelect,
  custom,
}: {
  label: string;
  /** The preset in force; none while the period is an exact one. */
  value: V | undefined;
  options: readonly { value: V; label: string }[];
  onSelect: (value: V) => void;
  custom: Custom;
}) {
  const format = useFormatter();
  const [open, setOpen] = useState(false);
  const chosen = options.find((o) => o.value === value);
  const exactLabel =
    custom.type === 'days'
      ? custom.label
      : format.dateTimeRange(
          new Date(custom.shown.since),
          new Date(custom.shown.until),
          'precise',
        );
  return (
    <Popover
      open={open}
      onOpenChange={setOpen}
      popupClassName="w-72"
      trigger={
        <Button size="lg" icon={TimeIcon} menu>
          <span className="sr-only">{label}: </span>
          {chosen?.label ?? exactLabel}
        </Button>
      }
    >
      <div className="flex flex-col p-1.5">
        {options.map((option) => (
          <button
            key={option.value}
            type="button"
            aria-pressed={option === chosen}
            onClick={() => {
              onSelect(option.value);
              setOpen(false);
            }}
            className={cn(
              'flex h-menu-item shrink-0 items-center rounded-md px-2.5 text-left text-control hover:bg-surface-selected hover:text-fg focus-visible:outline-2 focus-visible:outline-ring',
              option === chosen ? 'text-fg' : 'text-fg-muted',
            )}
          >
            <span className="flex-1">{option.label}</span>
            {option === chosen && <SelectedIcon size="sm" />}
          </button>
        ))}
      </div>
      <CustomRange
        custom={custom}
        active={!chosen}
        onDone={() => setOpen(false)}
      />
    </Popover>
  );
}

/** Both ends, applied together: one alone is rarely the period wanted. */
function CustomRange({
  custom,
  active,
  onDone,
}: {
  custom: Custom;
  active: boolean;
  onDone: () => void;
}) {
  const t = useTranslations('table');
  const offsetAt = offsetOf(useFormatter());
  const id = useId();
  const days = custom.type === 'days';
  const [from, setFrom] = useState(() =>
    days ? custom.from : toWallTime(custom.shown.since, offsetAt),
  );
  const [to, setTo] = useState(() =>
    days ? custom.to : toWallTime(custom.shown.until, offsetAt),
  );

  const typed = days
    ? typedDays(from, to)
    : typedPeriod(from, to, offsetAt, custom.maxMs);
  const problem = typeof typed === 'string' ? typed : undefined;
  const messages: Record<PeriodProblem, string> = {
    incomplete: t('periodIncomplete'),
    order: t('periodOrder'),
    long: t('periodLong', {
      hours: days ? 0 : (custom.maxMs ?? 0) / HOUR_MS,
    }),
  };

  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (typeof typed === 'string') return;
    if (custom.type === 'days') custom.onApply(from, to);
    else custom.onApply(typed);
    onDone();
  };
  const end = (name: 'from' | 'to', value: string, set: typeof setFrom) => (
    <label className="flex items-center gap-2 text-fg-subtle text-meta">
      <span className="w-10 shrink-0">{t(name)}</span>
      <Input
        type={days ? 'date' : 'datetime-local'}
        step={days ? undefined : 1}
        size="sm"
        boxClassName="flex-1"
        value={value}
        aria-invalid={problem !== undefined}
        aria-describedby={id}
        onChange={(event) => set(event.target.value)}
      />
    </label>
  );
  return (
    <form
      aria-label={t('customRange')}
      onSubmit={submit}
      className="flex flex-col gap-2 border-border-subtle border-t p-3"
    >
      <span className="flex items-center justify-between text-control text-fg-muted">
        {t('customRange')}
        {active && <SelectedIcon size="sm" className="text-fg" />}
      </span>
      {end('from', from, setFrom)}
      {end('to', to, setTo)}
      <p
        id={id}
        role="status"
        className="text-danger-fg text-meta empty:hidden"
      >
        {problem && messages[problem]}
      </p>
      <Button
        type="submit"
        size="sm"
        className="self-end"
        disabled={problem !== undefined}
      >
        {t('applyRange')}
      </Button>
    </form>
  );
}

/** Whole days compare as text, and one alone is a period. */
function typedDays(from: string, to: string): Period | PeriodProblem {
  if (!from || !to) return 'incomplete';
  return from > to ? 'order' : { since: from, until: to };
}
