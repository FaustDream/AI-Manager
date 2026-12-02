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
  /** 组头右侧的一句话口径说明 */
  note: string;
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
  variant: 'rows',
  creditLabel: '积分',
  note: '余额按平台返回',
  dot: 'bg-accent',
};

const CONFIG: Record<string, Partial<PlatformPresentation>> = {
  workbuddy: {
    variant: 'rows',
    creditLabel: '积分',
    note: '扫码号可切客户端，网页号只做查询',
    dot: 'bg-accent',
  },
  workbuddy_intl: {
    variant: 'rows',
    creditLabel: '积分',
    note: '国际版不走签到与旅行',
    dot: 'bg-info',
  },
  qoder: {
    variant: 'rows',
    creditLabel: '积分',
    note: '余额与签到按平台返回',
    dot: 'bg-ok',
  },
  qoder_intl: {
    variant: 'rows',
    creditLabel: '积分',
    note: '国际版按平台返回的余额展示',
    dot: 'bg-ok',
  },
  zcode: {
    variant: 'cards',
    creditLabel: '余额 / 配额',
    note: '卡片显示最紧窗口的剩余配额',
    dot: 'bg-iris',
  },
  doubao: {
    variant: 'cards',
    creditLabel: '积分',
    note: '只读余额，签到请在客户端完成',
    dot: 'bg-warn',
  },
  ima: {
    variant: 'cards',
    creditLabel: '算力',
    note: '算力与签到同源，刷新即带回结论',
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
