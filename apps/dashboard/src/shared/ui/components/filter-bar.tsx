import { QueryBar, type QueryField } from '@rustrak/ui';
import { type ReactNode, useEffect, useMemo, useState } from 'react';
import { toast } from 'sonner';
import { useTranslations } from 'use-intl';
import {
  type FilterField,
  fieldPatch,
  findValue,
  isSentence,
  markValue,
  readField,
} from '@/shared/lib/filter-menu';
import type { ListParam } from '@/shared/lib/filters';
import { barFilters, barPatch } from '@/shared/lib/table-query';
import { FilterRow } from './filter-row';

/** What a page takes to be filtered, by its bar or by its buttons. */
export interface Filterable {
  fields: FilterField[];
  /** The page's validated search: `q` and the fields' params. */
  search: object & { q?: string };
  onChange: (patch: Record<string, ListParam | undefined>) => void;
}

/**
 * A page's search and filters as Rustrak's query bar: `team_id:3
 * status:active prod` in one field, with suggestions, over a button for each
 * filter. Both write the page's own URL params, so the loader and the API are
 * untouched.
 */
export function FilterBar({
  fields,
  search,
  onChange,
  placeholder,
  children,
  trailing,
  searches = true,
}: Filterable & {
  /** Whether the page has a free search, besides its filters. */
  searches?: boolean;
  placeholder?: string;
  /** Before the bar: the period. */
  children?: ReactNode;
  /** A note after it. */
  trailing?: ReactNode;
}) {
  const t = useTranslations('table');
  const barFields = useMemo<QueryField[]>(() => {
    const kept = fields.map(
      ({ exclude: _, ...field }): QueryField => ({
        ...field,
        variant: field.options ? 'options' : 'text',
      }),
    );
    // Leaving out comes after all there is to keep.
    const left = kept
      .filter((_, index) => fields[index].exclude)
      .map((field) => ({
        ...field,
        key: `exclude_${field.key}`,
        label: t('excludedField', { field: field.label }),
      }));
    return [...kept, ...left];
  }, [fields, t]);
  const keys = barFields.map((field) => field.key);
  const sentences = fields.filter(isSentence).map((field) => field.key);
  const texts = barFields.filter((f) => !f.options).map((f) => f.key);
  const filters = barFilters(keys, search, texts);
  // One with nothing to pick (no labels yet) would lead nowhere.
  const usable = (field: { key: string; options?: readonly unknown[] }) =>
    field.options?.length !== 0 || filters.some((f) => f.id === field.key);

  // Words that became a filter have to leave the input. The bar rewrites it
  // when its search changes, so they pass through as one and go.
  const [taken, setTaken] = useState('');
  useEffect(() => setTaken(''), [taken]);
  // Without a search, a bare word is a value: `acme` filters by that team.
  const pickWord = (typed: string) => {
    const found = findValue(fields, typed);
    if (!found) {
      toast.error(t('noFilterMatches', { text: typed }));
      return;
    }
    const filter = readField(search, found.field);
    if (!filter.values.includes(found.value))
      onChange(
        fieldPatch(
          found.field,
          markValue(found.field, filter, found.value, filter.exclude),
        ),
      );
  };
  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap items-start gap-2">
        {children}
        <div className="flex min-w-72 flex-1">
          <QueryBar
            fields={barFields.filter(usable)}
            filters={filters}
            search={taken || (searches ? (search.q ?? '') : '')}
            placeholder={placeholder}
            onChange={(next) => {
              const patch = barPatch(keys, next, sentences, search);
              if (!searches || next.search.trim() !== (patch.q ?? ''))
                setTaken(next.search);
              if (searches || !patch.q) onChange(patch);
              else pickWord(String(patch.q));
            }}
          />
        </div>
        {trailing && (
          <span className="flex h-control-lg items-center text-fg-subtle text-meta">
            {trailing}
          </span>
        )}
      </div>
      {fields.some(usable) && (
        <FilterRow
          fields={fields.filter(usable)}
          search={search}
          onChange={onChange}
        />
      )}
    </div>
  );
}
