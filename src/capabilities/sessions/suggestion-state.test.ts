import { describe, expect, it } from 'vitest';
import { selectableSuggestionCount } from './suggestion-state';

describe('selectableSuggestionCount', () => {
  it('没有建议时不可全选', () => {
    expect(selectableSuggestionCount([])).toBe(0);
  });

  it('只统计写出标题的建议，空白建议不参与全选', () => {
    expect(
      selectableSuggestionCount([
        { suggestion: '第一句提问' },
        { suggestion: '   ' },
        { suggestion: '另一句' },
      ]),
    ).toBe(2);
  });
});
