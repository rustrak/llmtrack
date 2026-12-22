import type { FilterOption, QueryField } from '@rustrak/ui';
import {
  filterParams,
  type ListFilter,
  type ListParam,
  listParam,
  readFilter,
} from './filters';

/** Something a page can be filtered by. */
export interface FilterField {
  /** The URL param: `team_id`, `status`. */
  key: string;
  label: string;
  icon?: QueryField['icon'];
  /** What it can be; without them it takes any text. */
  options?: readonly FilterOption[];
  /** Whether several values can hold at once. Default true. */
  multiple?: boolean;
  /** Whether values can be left out instead, as `exclude_<key>`. */
  exclude?: boolean;
}

/** Free text that holds once is a sentence: its commas are not separators. */
export const isSentence = (field: FilterField) =>
  !field.options && field.multiple === false;

/** The field's filter in a page's search. */
export function readField(search: object, field: FilterField): ListFilter {
  if (isSentence(field)) {
    const said = (search as Record<string, unknown>)[field.key];
    return { values: said ? [String(said)] : [], exclude: false };
  }
  const filter = readFilter(search, field.key);
  // Unset reads as "is", which is what picking a first value means.
  return filter.values.length > 0 ? filter : { values: [], exclude: false };
}

/** The URL patch that sets the field to `filter`. */
export function fieldPatch(
  field: FilterField,
  filter: ListFilter,
): Record<string, ListParam | undefined> {
  if (field.exclude) return filterParams(field.key, filter);
  return {
    [field.key]: isSentence(field)
      ? filter.values[0]
      : listParam(filter.values),
  };
}

/**
 * `value` pressed to keep it, or to leave it out; pressed again, let go. A
 * filter does one or the other, so changing sides starts over with `value`.
 */
export function markValue(
  field: FilterField,
  filter: ListFilter,
  value: string,
  exclude: boolean,
): ListFilter {
  const same = filter.exclude === exclude ? filter.values : [];
  const values = same.includes(value)
    ? same.filter((v) => v !== value)
    : [...(field.multiple === false ? [] : same), value];
  return { values, exclude: exclude && values.length > 0 };
}

const fold = (text: string) =>
  text
    .normalize('NFD')
    .replace(/\p{Diacritic}/gu, '')
    .toLowerCase();
const matches = (label: string, typed: string) =>
  fold(label).includes(fold(typed.trim()));

/** The values to list for a filter, narrowed by what is typed. */
export function valueRows(
  field: FilterField,
  chosen: readonly string[],
  typed = '',
): FilterOption[] {
  // Chosen but not offered (deleted, or typed in the URL): listed, to untick.
  const others = chosen
    .filter((value) => !field.options?.some((o) => o.value === value))
    .map((value) => ({ value, label: value }));
  return [...(field.options ?? []), ...others].filter((o) =>
    matches(o.label, typed),
  );
}

/** The value someone typed without saying whose it is: `acme`. */
export function findValue(
  fields: readonly FilterField[],
  typed: string,
): { field: FilterField; value: string } | undefined {
  const all = fields.flatMap((field) =>
    (field.options ?? []).map((option) => ({ field, option })),
  );
  const found =
    all.find(({ option }) => fold(option.label) === fold(typed.trim())) ??
    all.find(({ option }) => matches(option.label, typed));
  return found && { field: found.field, value: found.option.value };
}
