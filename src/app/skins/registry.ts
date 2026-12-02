// 主题 → 版式骨架的唯一映射。页面只声明槽位，不写死区块顺序。
//
// 全站只保留柔和现代风；注册表保留槽位结构，便于以后加版式时不必再动 page.tsx。
// 未指定主题时回落到同一骨架，不白屏、不重复请求。
import type { ThemeChoice } from '@/lib/theme';
import { SoftAccountLayout } from './soft';
import type { AccountLayout } from './types';

const LAYOUTS: Partial<Record<Exclude<ThemeChoice, ''>, AccountLayout>> = {
  soft: SoftAccountLayout,
};

export function getAccountLayout(theme: ThemeChoice): AccountLayout {
  return (theme && LAYOUTS[theme]) || SoftAccountLayout;
}
