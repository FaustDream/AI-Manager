/** 只有能写出标题的建议才值得被「全选」；空建议即使勾上也不会写入。 */
export function selectableSuggestionCount(
  items: readonly { suggestion: string }[],
): number {
  return items.filter((item) => item.suggestion.trim().length > 0).length;
}
