/** 导出范围对应的实际单数；空范围不该产出只有表头的空文件。 */
export function exportTargetCount(
  scope: 'filtered' | 'selected',
  filteredCount: number,
  selectedCount: number,
): number {
  return scope === 'selected' ? selectedCount : filteredCount;
}
