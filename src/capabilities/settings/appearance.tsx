// 外观：界面字号。
//
// 视觉风格已固定为柔和现代风，导航固定为顶部标签；两者不再提供切换入口。
// 字号是「所见即所得」——点下去立刻生效，不给「保存」按钮。
import { useState } from 'react';
import { cn } from '@/components/ui/button';
import { Section } from '@/components/ui/card';
import { Hint } from '@/components/ui';
import { applyFont } from '@/lib/theme';
import { loadFontChoice, saveFontChoice, type FontChoice } from '@/lib/ui-state';

export function AppearancePane() {
  const [font, setFont] = useState<FontChoice>(loadFontChoice);

  return (
    <Section title="外观">
      <fieldset>
        <legend className="mb-2 text-xs font-medium text-fg2">
          <Hint content="正文、表格与说明文字一起放大；只影响本机显示，不写进运行配置" focusable={false}>
            界面字号
          </Hint>
        </legend>
        <div className="flex flex-wrap items-center gap-3">
          {(['standard', 'large'] as const).map((key) => (
            <label
              key={key}
              className={cn(
                'flex cursor-pointer items-center gap-2 rounded-md border px-3 py-1.5 text-sm transition-colors duration-[var(--dur-1)]',
                font === key
                  ? 'border-accent bg-accent-soft text-accent-strong'
                  : 'border-line text-fg2 hover:bg-hover',
              )}
            >
              <input
                type="radio"
                name="aim-font"
                className="h-3.5 w-3.5 accent-[var(--color-accent)]"
                checked={font === key}
                onChange={() => {
                  setFont(key);
                  applyFont(key);
                  saveFontChoice(key);
                }}
              />
              {key === 'standard' ? '标准' : '大（每档 +1px）'}
            </label>
          ))}
        </div>
      </fieldset>
    </Section>
  );
}
