// hub 的展示件：分区卡片外壳、清单行密度、来源标签。
// 从 page.tsx 拆出——纯展示、无业务状态，没有理由和页面状态机挤在一个文件里。
import type { ReactNode } from 'react';
import { Tag } from '@/components/ui';

/**
 * 库/清单风的行密度：单元格与卡片头共用 px-4 起线、py-3 行高。
 * 数值都来自项目 4px 网格（--space-4 / --space-3），比账号中心的密集表格松一档，
 * 但仍是同一套底座刻度——差异靠密度，不靠第二套组件或新色值。
 */
export const hubListDensity = '[&_th]:px-4 [&_th]:py-3 [&_td]:px-4 [&_td]:py-3';

/** hub 各分区共用的卡片外壳：标题 + 定位 + 右侧动作。页内每张分区卡片同款。 */
export function PaneCard({
  title,
  hint,
  actions,
  children,
}: {
  title: ReactNode;
  hint?: string;
  actions?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="overflow-hidden rounded-[20px] border border-line bg-card shadow-card">
      <div className="flex flex-wrap items-center justify-between gap-3 border-b border-line bg-bg/60 px-4 py-3">
        <div className="flex min-w-0 flex-wrap items-baseline gap-x-3 gap-y-1">
          <h2 className="text-md font-semibold text-fg">{title}</h2>
          {hint && <span className="text-xs text-muted">{hint}</span>}
        </div>
        {actions && <div className="flex flex-wrap items-center gap-2">{actions}</div>}
      </div>
      <div className="overflow-x-auto">{children}</div>
    </div>
  );
}

/**
 * 来源标签：个人技能 / 官方（收录自某软件 / 软件自带）。
 *
 * 需求要求两类来源不能混在一个无标识的列表里，所以每条都带一个标签：
 * 个人用 accent 描边，官方一律灰色并写明出处。
 */
export function SourceTag({
  kind,
  from,
  label,
}: {
  /** manual = 个人；official = 收录自某软件；builtin = 软件自带（不在分发库里） */
  kind: 'manual' | 'official' | 'builtin';
  /** 收录来源：平台键（界面自己换成平台名） */
  from?: string;
  /** 平台键 → 显示名 */
  label?: (key: string) => string;
}) {
  if (kind === 'builtin') {
    return (
      <Tag tone="muted" className="shrink-0 rounded-full px-2">
        自带
      </Tag>
    );
  }
  if (kind === 'official') {
    const name = from ? (label?.(from) ?? from) : '某软件';
    return (
      <Tag tone="muted" className="shrink-0 rounded-full px-2">
        收录·{name}
      </Tag>
    );
  }
  return (
    <Tag tone="accent" className="shrink-0 rounded-full px-2">
      个人
    </Tag>
  );
}
