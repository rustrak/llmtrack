import { describe, expect, it } from 'vitest';
import {
  type FilterField,
  fieldPatch,
  findValue,
  markValue,
  readField,
  valueRows,
} from './filter-menu';

const team: FilterField = {
  key: 'team_id',
  label: 'Equipo',
  exclude: true,
  options: [
    { value: '3', label: 'Acme' },
    { value: '8', label: 'Ámbar' },
  ],
};
const status: FilterField = {
  key: 'status',
  label: 'Estado',
  multiple: false,
  options: [{ value: 'error', label: 'Errores' }],
};
const customer: FilterField = { key: 'end_user', label: 'Cliente' };
const text: FilterField = { key: 'text', label: 'Dice', multiple: false };

describe('a filter in the URL', () => {
  it('reads kept and left-out values; unset is kept', () => {
    expect(readField({ team_id: 3 }, team)).toEqual({
      values: ['3'],
      exclude: false,
    });
    expect(readField({ exclude_team_id: '3,8' }, team)).toEqual({
      values: ['3', '8'],
      exclude: true,
    });
    expect(readField({}, team)).toEqual({ values: [], exclude: false });
  });

  it('writes one side and clears the other', () => {
    expect(fieldPatch(team, { values: ['3'], exclude: true })).toEqual({
      team_id: undefined,
      exclude_team_id: 3,
    });
    expect(fieldPatch(team, { values: [], exclude: true })).toEqual({
      team_id: undefined,
      exclude_team_id: undefined,
    });
  });

  it('never writes an exclusion the server does not know', () => {
    expect(fieldPatch(status, { values: ['error'], exclude: false })).toEqual({
      status: 'error',
    });
  });

  it('keeps a sentence whole, commas and digits included', () => {
    for (const said of ['hola, mundo', '404']) {
      const patch = fieldPatch(text, { values: [said], exclude: false });
      expect(patch).toEqual({ text: said });
      expect(readField(patch, text).values).toEqual([said]);
    }
  });
});

describe('marking a value', () => {
  const kept = (...values: string[]) => ({ values, exclude: false });
  const left = (...values: string[]) => ({ values, exclude: true });

  it('keeps several, and a second press lets go', () => {
    expect(markValue(team, kept('3'), '8', false)).toEqual(kept('3', '8'));
    expect(markValue(team, kept('3', '8'), '3', false)).toEqual(kept('8'));
  });

  it('leaves out the same way', () => {
    expect(markValue(team, left('3'), '8', true)).toEqual(left('3', '8'));
    expect(markValue(team, left('3'), '3', true)).toEqual(kept());
  });

  it('starts over on the other side, which the server reads as one', () => {
    expect(markValue(team, kept('3', '8'), '3', true)).toEqual(left('3'));
    expect(markValue(team, left('3', '8'), '8', false)).toEqual(kept('8'));
  });

  it('replaces where only one can hold', () => {
    expect(markValue(status, kept('active'), 'error', false)).toEqual(
      kept('error'),
    );
    expect(markValue(status, kept('error'), 'error', false)).toEqual(kept());
  });
});

describe('a value typed on its own', () => {
  it('finds the filter it belongs to, whole names first', () => {
    const other = {
      ...team,
      key: 'other',
      options: [{ value: '1', label: 'Acm' }],
    };
    expect(findValue([team, other], 'acm')).toEqual({
      field: other,
      value: '1',
    });
    expect(findValue([team], 'acm')).toMatchObject({ field: team });
    expect(findValue([team, customer], 'nobody')).toBeUndefined();
  });
});

describe('the values of a filter', () => {
  const labels = (field: FilterField, values: string[], typed = '') =>
    valueRows(field, values, typed).map((o) => o.label);

  it('still lists a chosen value that is not offered', () => {
    expect(labels(team, ['99'])).toEqual(['Acme', 'Ámbar', '99']);
    expect(labels(team, [], 'acm')).toEqual(['Acme']);
  });

  it('ignores case and accents', () => {
    expect(labels(team, [], 'AMB')).toEqual(['Ámbar']);
  });

  it('has only the chosen ones where any text goes', () => {
    expect(labels(customer, ['bob'])).toEqual(['bob']);
  });
});
