// 账号中心按平台分组时的展示注册表。
//
// 每个平台的「积分」口径并不一样（余额、算力、余额+配额），所以版式不共用一套：
// 注册表只决定这一组怎么摆、用什么口径文案，取值仍全部来自 columns.ts 的 cell()，
// 命令、查询键与后端语义不碰。
import type { AccountView } from '@/lib/types';
import { featurePlatform } from '@/lib/features';
import { creditUnit } from './credit-unit';

export type PlatformVariant = 'rows' | 'cards';

export interface PlatformPresentation {
  /** 这一组账号的展示版式 */
  variant: PlatformVariant;
  /** 积分列在这一组里叫什么 */
  creditLabel: string;
  /** 组头色点，Tailwind 令牌类（整串写死，保证扫描器能收集） */
  dot: string;
}

export interface AccountGroup {
  key: string;
  label: string;
  rows: AccountView[];
  presentation: PlatformPresentation;
}

const DEFAULT: PlatformPresentation = {
  variant: 'cards',
  creditLabel: '积分',
  dot: 'bg-accent',
};

// 积分制平台（ima / WorkBuddy 国内·国际 / Trae / 豆包…）统一用卡片容器：
// 视觉口径一致，用户扫一眼就知道「这一格是余额，点得开」。
// ZCode 仍是配额制，creditLabel 保留自己的说法，但版式同样走卡片。
const CONFIG: Record<string, Partial<PlatformPresentation>> = {
  workbuddy: {
    variant: 'cards',
    creditLabel: '积分',
    dot: 'bg-accent',
  },
  workbuddy_intl: {
    variant: 'cards',
    creditLabel: '积分',
    dot: 'bg-info',
  },
  qoder: {
    variant: 'cards',
    creditLabel: '积分',
    dot: 'bg-ok',
  },
  qoder_intl: {
    variant: 'cards',
    creditLabel: '积分',
    dot: 'bg-ok',
  },
  trae: {
    variant: 'cards',
    creditLabel: '积分',
    dot: 'bg-ok',
  },
  zcode: {
    variant: 'cards',
    creditLabel: '余额 / 配额',
    dot: 'bg-iris',
  },
  doubao: {
    variant: 'cards',
    creditLabel: '积分',
    dot: 'bg-warn',
  },
  ima: {
    variant: 'cards',
    creditLabel: '算力',
    dot: 'bg-info',
  },
};

/**
 * 签到随账号自动参与的平台：卡片上不摆「参与自动签到」开关，也不必手动打开。
 * 与后端 `task_resolver::checkin_automatic` 同一口径；只决定入口显隐，不改任何任务行为。
 */
const AUTO_CHECKIN_PLATFORMS = new Set(['trae', 'ima']);
export const checkinIsAutomatic = (platform: string): boolean =>
  AUTO_CHECKIN_PLATFORMS.has(platform);

export function presentationFor(key: string, platform: string): PlatformPresentation {
  const configured = CONFIG[key] ?? {};
  return {
    ...DEFAULT,
    ...configured,
    // ima 的单位由唯一口径文件给出，不在这里复制一份
    creditLabel: configured.creditLabel ?? creditUnit(platform),
  };
}

// 重新授权是针对单个账号的，放账号卡片，不进组头。
// 活动领取也不在组头：ZCode 的领取连同安全验证都在账号库自己的工具条里（zcode/ZcodeGroup）。
export type GroupActionKey = 'renew' | 'quota';

export interface GroupAction {
  key: GroupActionKey;
  label: string;
  icon: 'laptop' | 'key' | 'link' | 'refresh';
}

export interface FeatureGateView {
  platforms: Record<string, Record<string, boolean>>;
  accounts: Record<string, Record<string, boolean>>;
}

/**
 * 功能开关的键：组操作 + 归到账号卡的重新授权 + 活动领取
 * （后端 feature_gates 同一套键；领取的开关由 ZCode 账号库读取）。
 */
export type FeatureKey = GroupActionKey | 'reauth' | 'claim';

/** 平台总闸关 = 入口不显示；账号开关关 = 入口还在但置灰。缺项按开处理。 */
export function gateVisible(gates: FeatureGateView | undefined, platform: string, key: FeatureKey): boolean {
  return gates?.platforms?.[platform]?.[key] ?? true;
}

export function gateUsable(gates: FeatureGateView | undefined, iid: string, key: FeatureKey): boolean {
  return gates?.accounts?.[iid]?.[key] ?? true;
}

/**
 * 平台行的操作口径：只摆这家平台「对所有账号都有意义」的写操作。
 *
 * 能力矩阵回答平台技术上支持什么，这张表回答操作该不该从账号行提到平台行——
 * 两者取交集，才不会给没有这项能力的平台画出入口。
 * 凭据形态决定入口组合：设备绑定型与 Cookie 型都只有重扫客户端
 * （豆包的云端只读校验也走这一项，见 list.tsx）；令牌由客户端续期后重扫，
 * 不再单独提供手动更新入口。重新授权针对单个账号，归账号卡片（见 list.tsx）。
 * 刷新全部额度对整组账号都有意义，所以归组头：模型免费额度按平台整批探测，
 * 一个按钮更新这一版的所有账号，不必逐个点卡片上的刷新。
 */
const GROUP_ACTIONS: Record<string, GroupActionKey[]> = {
  workbuddy: ['renew', 'quota'],
  workbuddy_intl: ['renew', 'quota'],
  qoder: ['renew'],
  qoder_intl: ['renew'],
  zcode: ['renew'],
  doubao: ['renew'],
  trae: ['renew'],
  ima: ['renew'],
};

export function groupActionsFor(
  key: string,
  capability: (platform: string, feature: string) => boolean,
  hasEnabledAccount: boolean,
): GroupAction[] {
  if (!hasEnabledAccount) return [];
  const configured = GROUP_ACTIONS[key] ?? ['renew'];
  const out: GroupAction[] = [];
  if (configured.includes('renew') && capability(key, 'renew')) {
    // 豆包没有可重扫的客户端：这条做的是云端只读校验，不能叫「重扫客户端」
    out.push({
      key: 'renew',
      label: key === 'doubao' ? '校验 Cookie' : '重扫客户端',
      icon: key === 'doubao' ? 'key' : 'laptop',
    });
  }
  // 额度探测不是平台能力矩阵里的一列，只看这张表：能力矩阵关掉重扫也不该藏掉它
  if (configured.includes('quota')) {
    out.push({ key: 'quota', label: '刷新全部额度', icon: 'refresh' });
  }
  return out;
}

/** 按平台分组，保持首次出现顺序；每组内保留传入顺序（排序/拖拽的结果）。 */
export function groupAccounts(rows: AccountView[]): AccountGroup[] {
  const groups: AccountGroup[] = [];
  const byKey = new Map<string, AccountGroup>();
  for (const row of rows) {
    const key = featurePlatform(row.platform, row.iid);
    let group = byKey.get(key);
    if (!group) {
      group = {
        key,
        label: row.platform_label,
        rows: [],
        presentation: presentationFor(key, row.platform),
      };
      byKey.set(key, group);
      groups.push(group);
    }
    group.rows.push(row);
  }
  return groups;
}
