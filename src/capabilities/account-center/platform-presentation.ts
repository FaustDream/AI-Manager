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

export function presentationFor(key: string, platform: string): PlatformPresentation {
  const configured = CONFIG[key] ?? {};
  return {
    ...DEFAULT,
    ...configured,
    // ima 的单位由唯一口径文件给出，不在这里复制一份
    creditLabel: configured.creditLabel ?? creditUnit(platform),
  };
}

export type GroupActionKey = 'renew' | 'token' | 'reauth' | 'claim';

export interface GroupAction {
  key: GroupActionKey;
  label: string;
  icon: 'laptop' | 'key' | 'link' | 'gift';
}

export interface FeatureGateView {
  platforms: Record<string, Record<string, boolean>>;
  accounts: Record<string, Record<string, boolean>>;
}

/** 平台总闸关 = 入口不显示；账号开关关 = 入口还在但置灰。缺项按开处理。 */
export function gateVisible(gates: FeatureGateView | undefined, platform: string, key: GroupActionKey): boolean {
  return gates?.platforms?.[platform]?.[key] ?? true;
}

export function gateUsable(gates: FeatureGateView | undefined, iid: string, key: GroupActionKey): boolean {
  return gates?.accounts?.[iid]?.[key] ?? true;
}

/**
 * 平台行的操作口径：只摆这家平台「对所有账号都有意义」的写操作。
 *
 * 能力矩阵回答平台技术上支持什么，这张表回答操作该不该从账号行提到平台行——
 * 两者取交集，才不会给 Qoder 画一个它根本没有的重新授权入口。
 * 凭据形态决定入口组合：设备绑定型只能重扫，Cookie 型校验 + 刷新 Token，
 * Refresh Token 型重扫 + 更新 Token，浏览器登录型还能重新授权。
 */
const GROUP_ACTIONS: Record<string, GroupActionKey[]> = {
  workbuddy: ['renew', 'token', 'reauth'],
  workbuddy_intl: ['renew', 'token', 'reauth'],
  qoder: ['renew'],
  qoder_intl: ['renew'],
  zcode: ['renew', 'reauth'],
  doubao: ['renew', 'token'],
  trae: ['renew'],
  ima: ['renew', 'token'],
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
  if (configured.includes('token')) {
    out.push({
      key: 'token',
      label: key === 'doubao' ? '刷新 Token' : '更新 Token',
      icon: 'key',
    });
  }
  if (configured.includes('reauth') && capability(key, 'login')) {
    out.push({ key: 'reauth', label: '重新授权', icon: 'link' });
  }
  // 活动领取完全交给能力矩阵：目前只有 ZCode，以后别的平台开了会自动出现
  if (capability(key, 'claim')) {
    out.push({ key: 'claim', label: '领取活动', icon: 'gift' });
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
