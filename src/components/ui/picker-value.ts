/** Radix Select 不接受空字符串选项值；用哨兵承接界面里的「全部/不限」。 */
export const PICKER_EMPTY = '__aim_empty__';

export function toPickerValue(value: string): string {
  return value === '' ? PICKER_EMPTY : value;
}

export function fromPickerValue(value: string): string {
  return value === PICKER_EMPTY ? '' : value;
}
