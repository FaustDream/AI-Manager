// hub 的展示件：分区卡片外壳、条目卡片网格、平台标签与报告文案。
// 从 page.tsx 拆出——纯展示、无业务状态；技能与 MCP 共用同一套卡片外观。
import type { ReactNode } from 'react';
import { Card, Tag } from '@/components/ui';
import type { Step } from '@/lib/types';

/**
 * 库/清单风的行密度：单元格与卡片头共用 px-4 起线、py-3 行高。
 * 表格页（本目录 storage.tsx）继续沿用；分发清单改成卡片网格后不再用它。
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

/** 把部署报告压成一句话。conflict 只由 MCP 写入产生：同名非本工具写入不覆盖。 */
export function reportText(steps: Step[]): string {
  return steps
    .map((s) => `${s.target}：${s.message}${s.conflict ? '（同名条目非本工具写入，未覆盖）' : ''}`)
    .join('\n');
}

/** 分发清单的卡片网格：两种视图共用，间距与断点只定在这一处。 */
export function ItemGrid({ children }: { children: ReactNode }) {
  return <div className="grid gap-3 p-4 md:grid-cols-2 xl:grid-cols-3">{children}</div>;
}

/** 分发条目卡片：技能 / MCP 共用外壳，头 / 身 / 尾三段对齐，风格一致。 */
export function ItemCard({
  head,
  body,
  foot,
}: {
  head: ReactNode;
  body: ReactNode;
  foot: ReactNode;
}) {
  return (
    <Card hover className="flex h-full flex-col gap-3">
      <div className="flex min-w-0 items-start gap-2">{head}</div>
      <div className="min-w-0 flex-1">{body}</div>
      <div className="flex flex-wrap items-center gap-2 border-t border-line pt-3">{foot}</div>
    </Card>
  );
}

/** 部署到的平台：synced 绿、stale 橙，一律小号描边标签；没部署给灰色占位。 */
export function PlatformTags({
  synced = [],
  stale = [],
}: {
  synced?: string[];
  stale?: string[];
}) {
  if (synced.length === 0 && stale.length === 0) {
    return (
      <Tag tone="muted" variant="outline" className="px-1.5 py-0.5 text-[11px]">
        未部署
      </Tag>
    );
  }
  return (
    <div className="flex flex-wrap items-center gap-1.5">
      {synced.map((name) => (
        <Tag key={`s-${name}`} tone="ok" variant="outline" className="px-1.5 py-0.5 text-[11px]">
          {name}
        </Tag>
      ))}
      {stale.map((name) => (
        <Tag key={`t-${name}`} tone="warn" variant="outline" className="px-1.5 py-0.5 text-[11px]">
          {name}
        </Tag>
      ))}
    </div>
  );
}
