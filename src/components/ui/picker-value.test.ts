import { describe, expect, it } from 'vitest';
import { PICKER_EMPTY, fromPickerValue, toPickerValue } from './picker-value';

describe('Picker 空值哨兵', () => {
  it('空字符串映射为哨兵，非空值原样保留', () => {
    expect(toPickerValue('')).toBe(PICKER_EMPTY);
    expect(toPickerValue('all')).toBe('all');
  });

  it('哨兵还原为空字符串，真正选中的值不受影响', () => {
    expect(fromPickerValue(PICKER_EMPTY)).toBe('');
    expect(fromPickerValue('all')).toBe('all');
  });
});
