// 视觉风格：全站固定柔和现代风（近白画布 / 浅灰卡片 / 深灰胶囊 / 极光 dock）。
// 原先的四套主题与「跟随系统」已移除：选择不再暴露，令牌只保留一份。
//
// 设置里的 ui.theme 仍可读写，是为了兼容旧配置；任何非空值都归一到 soft，
// 不再产生第二套界面。字号仍走 localStorage（纯显示偏好，见 ui-state.ts）。
import { useSyncExternalStore } from 'react';
import { queryCmd } from '@/lib/cmd';
import { loadFontChoice, saveFontChoice, saveThemeHint, type FontChoice } from '@/lib/ui-state';

export type ThemeChoice = '' | 'soft';

/** 风格元数据：设置页与首屏展示共用一份，不再有多套色带。 */
export interface ThemeStyle {
  key: 'soft';
  name: string;
  note: string;
  swatch: [string, string, string, string];
  dark: false;
}

export const THEME_STYLES: readonly ThemeStyle[] = [
  {
    key: 'soft',
    name: '柔和现代风',
    note: '冷白画布 · 浅灰卡片 · 墨蓝焦点',
    swatch: ['#f9fcff', '#f4f7fb', '#1d60bc', '#a8d8d2'],
    dark: false,
  },
];

/** 所有旧键位（business / tech / minimal / light / dark…）都归一到唯一风格。 */
export function normalizeTheme(_raw: unknown): ThemeChoice {
  return 'soft';
}

export function applyTheme(_choice: ThemeChoice): void {
  document.documentElement.setAttribute('data-theme', 'soft');
  saveThemeHint('soft');
}

/** 字号：标准档不设属性（用 @theme 默认值），大档覆盖 --text-* 令牌。 */
export function applyFont(choice: FontChoice): void {
  const root = document.documentElement;
  if (choice === 'large') root.setAttribute('data-font', 'large');
  else root.removeAttribute('data-font');
}

/** 启动时读一次并落地：字号不落后端，首屏即生效，不会先小后大闪一下。 */
export function loadFont(): FontChoice {
  const choice = loadFontChoice();
  applyFont(choice);
  return choice;
}

export function saveFont(choice: FontChoice): void {
  applyFont(choice);
  saveFontChoice(choice);
}

// ── 当前风格的可观察快照 ──────────────────────────────────────────────
let current: ThemeChoice = 'soft';
const choiceListeners = new Set<() => void>();

function setCurrent(next: ThemeChoice): void {
  if (current === next) return;
  current = next;
  for (const cb of choiceListeners) cb();
}

export async function loadTheme(): Promise<ThemeChoice> {
  try {
    await queryCmd('settings_get', { key: 'ui.theme' });
  } catch {
    // 读不到设置也用唯一风格，不影响界面
  }
  applyTheme('soft');
  setCurrent('soft');
  return 'soft';
}

export async function saveTheme(_choice: ThemeChoice): Promise<void> {
  applyTheme('soft');
  setCurrent('soft');
  await queryCmd('settings_set', { key: 'ui.theme', value: 'soft' }).catch(() => {});
}

/** 订阅当前风格（设置页仍读取同一份选择）。 */
export function useThemeChoice(): ThemeChoice {
  return useSyncExternalStore(
    (cb) => {
      choiceListeners.add(cb);
      return () => choiceListeners.delete(cb);
    },
    () => current,
  );
}
