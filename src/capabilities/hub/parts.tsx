// hub 的展示件：平台选择器（已部署/已存在的平台锁定）、子标签页、来源标签。
// 从 page.tsx 拆出——纯展示、无业务状态，没有理由和页面状态机挤在一个文件里。
import { Checkbox } from '@/components/ui/form';
import { Tabs, Tag } from '@/components/ui';
import type { HubSnapshot } from '@/lib/types';

export function TargetPicker({
  targets,
  picked,
  onToggle,
  onAll,
  locked,
  lockedLabel,
  hints,
}: {
  targets: HubSnapshot['targets'];
  picked: Set<string>;
  onToggle: (key: string) => void;
  /** 只回传可选项的 key：已部署的平台不参与全选 */
  onAll: (keys: string[]) => void;
  /** 已部署的平台：显示为已勾选且不可再选，避免重复部署 */
  locked?: Set<string>;
  /** 锁定项的角标文案（技能用「已部署」、MCP 用「已存在」） */
  lockedLabel?: string;
  /** 未锁定但需要提示的平台（例如「待更新」） */
  hints?: Record<string, string>;
}) {
  const selectable = targets.filter((t) => !locked?.has(t.key));
  const pickedCount = selectable.filter((t) => picked.has(t.key)).length;
  const all = selectable.length > 0 && pickedCount === selectable.length;
  return (
    <div className="flex flex-col gap-3">
      {/* 全选属于对话框里的平台选择，不是技能表的行选择；条上直接给计数，省掉一行解释 */}
      <div className="flex items-center justify-between rounded-full border border-line bg-bg/60 px-3 py-2 text-xs text-muted">
        <label className="flex cursor-pointer items-center gap-2">
          <Checkbox checked={all} onChange={() => onAll(all ? [] : selectable.map((t) => t.key))} />
          全选可写平台
        </label>
        <span className="tabular-nums">{pickedCount}/{selectable.length} 已选</span>
      </div>
      {/* 双列选项卡：click 面大、选中态柔和，比一排小 checkbox 好点也好扫 */}
      <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
        {targets.map((t) => {
          const isLocked = locked?.has(t.key) ?? false;
          const checked = isLocked || picked.has(t.key);
          return (
            <label
              key={t.key}
              className={`flex min-h-10 items-center gap-2 rounded-2xl border px-3 py-2 text-md transition-colors duration-[var(--dur-1)] ${
                isLocked
                  ? 'cursor-not-allowed border-line bg-bg/50 text-muted'
                  : `cursor-pointer ${checked ? 'border-accent bg-accent-soft font-medium text-fg' : 'border-line bg-card hover:border-line-strong hover:bg-hover/50'}`
              }`}
            >
              <Checkbox checked={checked} disabled={isLocked} onChange={() => onToggle(t.key)} />
              <span className="min-w-0 flex-1 truncate">{t.label}</span>
              {isLocked && (
                <span className="shrink-0 rounded-full bg-bg px-2 py-0.5 text-xs text-muted">
                  {lockedLabel ?? '已部署'}
                </span>
              )}
              {!isLocked && hints?.[t.key] && (
                <span className="shrink-0 rounded-full bg-warn-soft px-2 py-0.5 text-xs text-warn">
                  {hints[t.key]}
                </span>
              )}
            </label>
          );
        })}
      </div>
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
      <Tag tone="muted" className="shrink-0 rounded-full px-2" title="这个软件自带或你自己放进来的，不在分发库里">
        自带
      </Tag>
    );
  }
  if (kind === 'official') {
    const name = from ? (label?.(from) ?? from) : '某软件';
    return (
      <Tag tone="muted" className="shrink-0 rounded-full px-2" title={`从 ${name} 的官方技能收录进来`}>
        收录·{name}
      </Tag>
    );
  }
  return (
    <Tag tone="accent" className="shrink-0 rounded-full px-2" title="手动导入或自行创建的个人技能">
      个人
    </Tag>
  );
}

export function SubTabs({
  value,
  onChange,
  items,
}: {
  value: string;
  onChange: (v: string) => void;
  items: { key: string; label: string }[];
}) {
  return (
    // 页内子视图沿用共享 solid 分段控件；这里只负责对齐，不重复写外壳
    <Tabs
      label="页内子视图"
      variant="solid"
      size="sm"
      value={value}
      onValueChange={onChange}
      className="self-start"
      items={items.map((it) => ({ value: it.key, label: it.label }))}
    />
  );
}
