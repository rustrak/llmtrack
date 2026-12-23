import {
  Button,
  cn,
  type FilterOption,
  Menu,
  NewIcon,
  Popover,
  SearchIcon,
  SegmentedControl,
  SegmentedItem,
  SelectedIcon,
} from '@rustrak/ui';
import { type RefObject, useRef, useState } from 'react';
import { useTranslations } from 'use-intl';
import {
  type FilterField,
  fieldPatch,
  markValue,
  readField,
  valueRows,
} from '@/shared/lib/filter-menu';
import type { ListFilter } from '@/shared/lib/filters';
import type { Filterable } from './filter-bar';

/** Filters always at hand; the rest wait in the menu until they are used. */
const QUICK = 3;

/**
 * The filters under the bar, one button each: `Team Acme, Globex`. Pressing
 * one opens its values. They write the same URL the bar does.
 */
export function FilterRow({ fields, search, onChange }: Filterable) {
  const t = useTranslations('table');
  // Ahead of the URL, which waits for the page's data: two values ticked in
  // a row must not lose the first. Dropped once the URL moves.
  const [ahead, setAhead] = useState({ of: search, search });
  const now = ahead.of === search ? ahead.search : search;
  const change: Filterable['onChange'] = (patch) => {
    setAhead({ of: search, search: { ...now, ...patch } });
    onChange(patch);
  };
  // Just taken from the menu: shown, and open, before it has a value.
  const [added, setAdded] = useState<string>();

  const isSet = (field: FilterField) => readField(now, field).values.length > 0;
  const applied = fields.filter(isSet);
  const shown = fields.filter(
    (field, index) => index < QUICK || field.key === added || isSet(field),
  );
  const rest = fields.filter((field) => !shown.includes(field));
  return (
    <div className="flex flex-wrap items-center gap-1.5">
      {shown.map((field) => (
        <FilterButton
          key={field.key}
          field={field}
          filter={readField(now, field)}
          startsOpen={field.key === added}
          onChange={(filter) => change(fieldPatch(field, filter))}
          onClose={() => setAdded(undefined)}
        />
      ))}
      {rest.length > 0 && (
        <Menu
          trigger={
            <Button variant="ghost" size="sm" icon={NewIcon}>
              {t('moreFilters')}
            </Button>
          }
          actions={rest.map((field) => ({
            id: field.key,
            label: field.label,
            icon: field.icon,
            onSelect: () => setAdded(field.key),
          }))}
        />
      )}
      {applied.length > 0 && (
        <Button
          variant="ghost"
          size="sm"
          className="ml-auto"
          onClick={() =>
            change(
              Object.assign(
                {},
                ...applied.map((field) =>
                  fieldPatch(field, { values: [], exclude: false }),
                ),
              ),
            )
          }
        >
          {t('clearFilters')}
        </Button>
      )}
    </div>
  );
}

function FilterButton({
  field,
  filter,
  startsOpen,
  onChange,
  onClose,
}: {
  field: FilterField;
  filter: ListFilter;
  startsOpen: boolean;
  onChange: (filter: ListFilter) => void;
  onClose: () => void;
}) {
  const t = useTranslations('table');
  const [open, setOpen] = useState(startsOpen);
  const body = useRef<HTMLDivElement>(null);
  const toggle = (next: boolean) => {
    setOpen(next);
    if (!next) onClose();
  };
  const { values } = filter;
  const labels = values
    .slice(0, 2)
    .map((v) => field.options?.find((o) => o.value === v)?.label ?? v);
  return (
    <Popover
      open={open}
      onOpenChange={toggle}
      // The search or the first value, not the "is" above them.
      initialFocus={() =>
        body.current?.querySelector<HTMLElement>('[data-row]') ?? true
      }
      popupClassName="w-64 overflow-hidden"
      trigger={
        <Button size="sm" icon={field.icon} menu selected={values.length > 0}>
          <span
            className={cn(values.length > 0 && 'font-normal text-fg-subtle')}
          >
            {field.label}
            {filter.exclude && ` ${t('filterIsNot')}`}
          </span>
          {values.length > 0 && (
            <span className="max-w-56 truncate">
              {labels.join(', ')}
              {values.length > 2 && ` +${values.length - 2}`}
            </span>
          )}
        </Button>
      }
    >
      <FilterValues
        body={body}
        field={field}
        filter={filter}
        onChange={onChange}
        onDone={() => toggle(false)}
      />
    </Popover>
  );
}

/** From how many values the list needs its own search. */
const MANY = 7;

function FilterValues({
  body,
  field,
  filter,
  onChange,
  onDone,
}: {
  body: RefObject<HTMLDivElement | null>;
  field: FilterField;
  filter: ListFilter;
  onChange: (filter: ListFilter) => void;
  onDone: () => void;
}) {
  const t = useTranslations('table');
  // Its own, as it can be chosen before there is any value to leave out.
  const [exclude, setExclude] = useState(filter.exclude);
  const [typed, setTyped] = useState('');
  const { options } = field;
  const rows = valueRows(field, filter.values, options ? typed : '');
  const mark = (value: string) => {
    onChange(markValue(field, filter, value, exclude));
    if (field.multiple === false) onDone();
  };
  const submit = () => {
    const text = typed.trim();
    if (options) {
      if (text && rows[0]) mark(rows[0].value);
      return;
    }
    if (text && !filter.values.includes(text)) mark(text);
    setTyped('');
    onDone();
  };
  return (
    <>
      {field.exclude && (
        <div className="border-border-subtle border-b p-2">
          <SegmentedControl
            aria-label={field.label}
            value={exclude ? 'not' : 'is'}
            onValueChange={(value) => {
              const next = value === 'not';
              setExclude(next);
              if (filter.values.length > 0)
                onChange({ ...filter, exclude: next });
            }}
          >
            <SegmentedItem value="is">{t('filterIs')}</SegmentedItem>
            <SegmentedItem value="not">{t('filterIsNot')}</SegmentedItem>
          </SegmentedControl>
        </div>
      )}
      <div
        ref={body}
        className="flex min-h-0 flex-col p-1.25"
        onKeyDown={(event) => {
          if (
            event.key === 'Enter' &&
            event.target instanceof HTMLInputElement
          ) {
            event.preventDefault();
            submit();
          } else moveFocus(event);
        }}
      >
        {(!options || options.length > MANY) && (
          <div className="mx-1 mt-1 mb-1.5 flex h-control-sm shrink-0 items-center gap-1.5 rounded-md border border-border-field bg-canvas px-2 focus-within:border-border-brand">
            <SearchIcon size="md" className="shrink-0 text-fg-ghost" />
            <input
              data-row
              value={typed}
              onChange={(event) => setTyped(event.target.value)}
              placeholder={
                options ? t('filterValuesPlaceholder') : t('typeValue')
              }
              aria-label={field.label}
              className="h-full w-full min-w-0 bg-transparent text-control text-fg outline-none placeholder:text-fg-placeholder"
            />
          </div>
        )}
        <div className="flex max-h-72 flex-col overflow-y-auto">
          {rows.map((option) => (
            <ValueRow
              key={option.value}
              option={option}
              checked={filter.values.includes(option.value)}
              onClick={() => mark(option.value)}
            />
          ))}
          {options && rows.length === 0 && (
            <p className="px-2.5 py-3 text-center text-control text-fg-ghost">
              {typed ? t('nothingMatches') : t('noValues')}
            </p>
          )}
        </div>
      </div>
    </>
  );
}

const TONE_DOT: Record<NonNullable<FilterOption['tone']>, string> = {
  error: 'bg-sev-error',
  warning: 'bg-sev-warning',
  info: 'bg-sev-info',
  brand: 'bg-surface-brand',
  neutral: 'bg-fg-ghost',
};

/** As the design system draws a value in a table's column filter. */
function ValueRow({
  option,
  checked,
  onClick,
}: {
  option: FilterOption;
  checked: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      data-row
      aria-pressed={checked}
      onClick={onClick}
      className="group/option flex h-menu-item shrink-0 select-none items-center gap-2.5 rounded-sm px-2.5 text-control text-fg-muted outline-none hover:bg-surface-selected hover:text-fg focus-visible:bg-surface-selected focus-visible:text-fg aria-pressed:text-fg"
    >
      <span
        aria-hidden
        className="flex size-3.5 shrink-0 items-center justify-center rounded-xs border border-border-control text-fg-on-brand group-aria-pressed/option:border-surface-brand group-aria-pressed/option:bg-surface-brand"
      >
        {checked && <SelectedIcon size="sm" />}
      </span>
      {option.tone && (
        <span
          aria-hidden
          className={cn(
            'size-dot shrink-0 rounded-pill',
            TONE_DOT[option.tone],
          )}
        />
      )}
      <span className="min-w-0 flex-1 truncate text-start">{option.label}</span>
    </button>
  );
}

/** The arrows walk the search and the values. */
function moveFocus(event: React.KeyboardEvent<HTMLElement>) {
  const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
  if (!step) return;
  event.preventDefault();
  const rows = [
    ...event.currentTarget.querySelectorAll<HTMLElement>('[data-row]'),
  ];
  const at = rows.indexOf(document.activeElement as HTMLElement);
  rows[(at + step + rows.length) % rows.length]?.focus();
}
