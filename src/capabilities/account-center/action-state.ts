// 账号中心工具条：把平台能力矩阵收敛成三个动作状态。
//
// 后端的一格同时给出三件事：平台有没有这个能力（available）、用户有没有关（enabled）、
// 不支持的原因（note）。这里只做一次解析，工具条按结果渲染，不再写
// `platform === 'workbuddy_intl'` 这类判断：
//   ready    —— 当前账号涉及的平台里至少有一条路可用；
//   disabled —— 平台支持，但用户在设置里关掉了；按钮保留并说明原因；
//   hidden   —— 这些平台全都没有这个能力；再摆按钮只会点了必然失败。
//
// 取不到矩阵 / 矩阵里查不到这一格时按 ready 处理，与 lib/features 的显示策略一致：
// 一次配置读取失败不该把界面上的入口全藏掉。
import { FEATURE_CHECKIN, FEATURE_CREDITS, FEATURE_RENEW } from '@/lib/features';
import type { FeatureMatrix } from '@/lib/types';

export type ActionState = 'ready' | 'disabled' | 'hidden';

export interface ActionAvailability {
  state: ActionState;
  /** 禁用或隐藏的原因；ready 时为空 */
  reason: string;
}

/**
 * 动作 → 能力列。按钮与命令一一对应，不再合并：
 * 「签到」只看 checkin，「刷新积分」只看 credits，「刷新凭据」只看 renew。
 */
export const ACTION_FEATURES = {
  checkin: [FEATURE_CHECKIN],
  credits: [FEATURE_CREDITS],
  'refresh-credentials': [FEATURE_RENEW],
} as const;

export type ToolbarAction = keyof typeof ACTION_FEATURES;

const DISABLED_BY_SETTING = '该功能已在「设置 → 常规 → 各软件功能」中关闭';
const NO_PLATFORM = '当前账号所属平台都不提供这个功能';

function cellOf(matrix: FeatureMatrix, platform: string, feature: string) {
  const index = matrix.features.findIndex((f) => f.key === feature);
  if (index < 0) return undefined;
  const row = matrix.platforms.find((p) => p.key === platform);
  return row?.cells[index];
}

export function resolveAction(
  matrix: FeatureMatrix | undefined,
  action: ToolbarAction,
  platforms: readonly string[],
): ActionAvailability {
  if (!matrix) return { state: 'ready', reason: '' };

  // 没有账号时按全平台算：首次打开也要能点「签到」「刷新积分」把余额拉回来。
  const scope = platforms.length > 0 ? platforms : matrix.platforms.map((p) => p.key);
  let anyEnabled = false;
  let anyAvailable = false;
  let capabilityNote = '';

  for (const platform of scope) {
    for (const feature of ACTION_FEATURES[action]) {
      const cell = cellOf(matrix, platform, feature);
      // 老后端没有这一列、或新平台还没进矩阵：按开处理，藏掉入口的代价比多一个按钮大
      if (!cell) return { state: 'ready', reason: '' };
      if (cell.available) {
        anyAvailable = true;
        if (cell.enabled) anyEnabled = true;
      } else if (!capabilityNote && cell.note) {
        capabilityNote = cell.note;
      }
    }
  }

  if (anyEnabled) return { state: 'ready', reason: '' };
  if (anyAvailable) return { state: 'disabled', reason: DISABLED_BY_SETTING };
  return { state: 'hidden', reason: capabilityNote || NO_PLATFORM };
}

export function resolveToolbarActions(
  matrix: FeatureMatrix | undefined,
  platforms: readonly string[],
): Record<ToolbarAction, ActionAvailability> {
  return {
    checkin: resolveAction(matrix, 'checkin', platforms),
    credits: resolveAction(matrix, 'credits', platforms),
    'refresh-credentials': resolveAction(matrix, 'refresh-credentials', platforms),
  };
}
