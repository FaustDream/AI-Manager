// 外观：界面字号。
//
// 视觉风格已固定为柔和现代风，导航固定为底部胶囊；两者不再提供切换入口。
// 字号是「所见即所得」——点下去立刻生效，不给「保存」按钮。
import { useState } from 'react';
import { cn } from '@/components/ui/button';
import { Section } from '@/components/ui/card';
import { applyFont } from '@/lib/theme';
import { loadFontChoice, saveFontChoice, type FontChoice } from '@/lib/ui-state';

export function AppearancePane() {
  const [font, setFont] = useState<FontChoice>(loadFontChoice);

  return (
    <Section title="外观">
      <fieldset>
        <legend className="mb-2 text-xs font-medium text-fg2">界面字号</legend>
        <div className="inline-flex flex-wrap items-center gap-1 rounded-full bg-bg/70 p-0.5">
          {(['standard', 'large'] as const).map((key) => (
            <label
              key={key}
              className={cn(
                'flex h-7 cursor-pointer items-center gap-2 rounded-full px-3 text-xs font-medium transition-colors duration-[var(--dur-1)]',
                font === key
                  ? 'bg-card text-fg shadow-card'
                  : 'text-fg2 hover:bg-hover',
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
              {key === 'standard' ? '标准' : '大（更易读）'}
            </label>
          ))}
        </div>
      </fieldset>
    </Section>
  );
}
