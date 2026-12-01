// 账号列表（非表格）：一行一个账号，靠留白、头像与语义色分区，不画网格线。
//
// 为什么不用 table：这个页面每天的动作是「扫一眼哪个号要处理」，表头 + 边框 + 列宽
// 把注意力分给了结构本身。行列表保留全部字段，但层级改成
//   身份（谁）→ 状态（能不能用）→ 资产（还有多少）→ 待办（今天做什么）
// 字段数据仍来自 columns.ts：格式化、健康装饰与排序口径只有一份，不另写一套。
//
// 拖拽排序、选中态、详情入口与操作列的行为与表格版完全一致：
// 这只是换了一层皮，不是换一套交互。
import { useMemo } from 'react';
import { Hint } from '@/components/ui';
import { cn } from '@/components/ui/button';
import { SkeletonBlock } from '@/components/ui/form';
import { ICONS, type IconName } from '@/components/ui/icons';
import type { AccountView } from '@/lib/types';
import { RowActions } from './actions';
import { COLUMNS, WEB_LOGIN_SOURCE, webLoginUsable, type Cell } from './columns';

type Badge = { text: string; tone: 'ok' | 'muted'; title: string };

const TONE_TEXT: Record<string, string> = {
  ok: 'text-ok',
  warn: 'text-warn',
  bad: 'text-bad',
  muted: 'text-muted',
};

function CellText({
  cell,
  strong,
  onOpen,
  openLabel,
}: {
  cell: Cell;
  /** 数值型字段放大一号：扫读时先看数字，再看说明 */
  strong?: boolean;
  onOpen?: () => void;
  openLabel?: string;
}) {
  const Icon = cell.icon ? ICONS[cell.icon as IconName] : null;
  return (
    <Hint content={cell.title} wide className={cn('block min-w-0', TONE_TEXT[cell.tone ?? '']) }>
      <span className="flex min-w-0 items-center gap-1.5 leading-tight">
        {Icon && <Icon size={13} className="shrink-0" />}
        {cell.text &&
          (onOpen ? (
            <button
              type="button"
              onClick={onOpen}
              aria-label={openLabel}
              className="min-w-0 cursor-pointer truncate text-left underline-offset-2 transition-colors duration-[var(--dur-1)] hover:text-accent hover:underline"
            >
              {cell.text}
            </button>
          ) : (
            <span className={cn('truncate', strong && 'text-[17px] font-semibold tabular-nums')}>
              {cell.text}
            </span>
          ))}
      </span>
      {cell.sub && <span className="block truncate text-xs leading-tight text-muted">{cell.sub}</span>}
    </Hint>
  );
}

export interface AccountListProps {
  rows: AccountView[];
  selected: string | null;
  onSelect: (iid: string) => void;
  currentSet: Set<string>;
  switchableSet: Set<string>;
  /** 当前账号 / 可切换两份查询都已成功：只有此时才敢说「仅网页登录」 */
  canJudgeSwitch: boolean;
  featureOn: (platform: string, feature: string) => boolean;
  canSwitch: (row: AccountView) => boolean;
  canRestore: (row: AccountView) => boolean;
  queryErrors: Record<string, string>;
  busy: boolean;
  switchingIid: string | null;
  switchedIid: string | null;
  dragging: string | null;
  dropAt: { iid: string; before: boolean } | null;
  startDrag: (event: React.PointerEvent<HTMLButtonElement>, iid: string) => void;
  moveRow: (iid: string, delta: number) => void;
  onSwitch: (row: AccountView) => void;
  onRestore: (row: AccountView) => void;
  onToggleEnabled: (row: AccountView) => void;
  onDelete: (row: AccountView) => void;
  loading: boolean;
  filtering: boolean;
  total: number;
}

export function AccountList(props: AccountListProps) {
  const { rows, selected, onSelect, loading } = props;

  // 列定义只取一次：cell 是纯函数，取值不产生副作用
  const byKey = useMemo(() => new Map(COLUMNS.map((col) => [col.key, col])), []);

  if (loading) {
    return (
      <div className="flex flex-col gap-2" aria-busy="true">
        {Array.from({ length: 4 }).map((_, i) => (
          <div key={i} className="flex items-center gap-4 rounded-xl bg-card px-4 py-4">
            <SkeletonBlock className="h-4 w-40" />
            <span className="flex-1" />
            <SkeletonBlock className="h-4 w-16" />
          </div>
        ))}
      </div>
    );
  }

  return (
    <ul className="flex flex-col gap-1.5" aria-label="账号列表">
      {rows.map((row) => {
        const isCurrent = props.currentSet.has(row.iid);
        const canSwitchAccount = props.switchableSet.has(row.iid);
        const badge: Badge | undefined = isCurrent
          ? { text: '当前登录', tone: 'ok', title: '客户端此刻登录的就是这个账号' }
          : row.platform === 'workbuddy' &&
              props.canJudgeSwitch &&
              props.canSwitch(row) &&
              !canSwitchAccount &&
              row.source === WEB_LOGIN_SOURCE
            ? {
                text: '仅网页登录',
                tone: 'muted',
                title:
                  `凭据来自网页登录：${webLoginUsable(row)}照常可用，` +
                  '只有「切换客户端登录态」做不了。要能切，需在客户端里登录一次这个账号',
              }
            : undefined;

        const isDragging = props.dragging === row.iid;
        const dropBefore = props.dropAt?.iid === row.iid && props.dropAt.before;
        const dropAfter = props.dropAt?.iid === row.iid && !props.dropAt.before;
        const selectedRow = selected === row.iid;
        const dim = !row.enabled;

        return (
          <li
            key={row.iid}
            data-iid={row.iid}
            className={cn(
              'group relative flex flex-wrap items-center gap-x-5 gap-y-2 rounded-xl bg-card px-3 py-3',
              'shadow-card transition-[background-color,box-shadow,opacity] duration-[var(--dur-1)]',
              'hover:bg-hover/60',
              selectedRow && 'bg-accent-soft/60 shadow-card-hover ring-1 ring-accent/25',
              props.switchingIid === row.iid && 'switch-pending',
              props.switchedIid === row.iid && 'switch-flash',
              isDragging && 'opacity-40',
              dim && 'opacity-60',
            )}
            style={
              dropBefore
                ? { boxShadow: 'inset 0 2px 0 var(--color-accent)' }
                : dropAfter
                  ? { boxShadow: 'inset 0 -2px 0 var(--color-accent)' }
                  : undefined
            }
          >
            {/* 拖拽柄：只占 16px，悬停才显形；Alt+↑/↓ 是同一动作的键盘入口 */}
            <button
              type="button"
              className="cursor-grab select-none rounded-sm px-0.5 text-xs text-muted/0 transition-colors duration-[var(--dur-1)] hover:text-muted group-hover:text-muted"
              onPointerDown={(e) => props.startDrag(e, row.iid)}
              onKeyDown={(e) => {
                if (!e.altKey || (e.key !== 'ArrowUp' && e.key !== 'ArrowDown')) return;
                e.preventDefault();
                props.moveRow(row.iid, e.key === 'ArrowUp' ? -1 : 1);
              }}
              style={{ touchAction: 'none' }}
              title="拖动排序；键盘：Alt+↑ 上移 / Alt+↓ 下移"
              aria-label={`调整「${row.name}」的顺序：拖动，或按 Alt+↑ / Alt+↓`}
            >
              ⠿
            </button>

            {/* 身份：昵称是唯一详情入口，平台与凭据来源降级成小字 */}
            <div className="flex min-w-[9rem] flex-1 flex-col gap-0.5">
              <span className="flex min-w-0 flex-wrap items-center gap-1.5">
                <CellText
                  cell={{ text: row.name, title: row.source ? `凭据来源：${row.source}` : undefined }}
                  onOpen={() => onSelect(row.iid)}
                  openLabel={`打开「${row.name}」的账号详情`}
                />
                {badge && (
                  <Hint content={badge.title}>
                    <span
                      className={cn(
                        'shrink-0 rounded-full px-2 py-0.5 text-[11px] leading-none',
                        badge.tone === 'ok'
                          ? 'bg-ok/10 text-ok'
                          : 'bg-hover text-muted',
                      )}
                    >
                      {badge.text}
                    </span>
                  </Hint>
                )}
                {!row.enabled && (
                  <span className="shrink-0 rounded-full bg-hover px-2 py-0.5 text-[11px] leading-none text-muted">
                    已停用
                  </span>
                )}
              </span>
              <span className="truncate text-xs text-muted">
                {row.platform_label}
                {row.note ? ` · ${row.note}` : ''}
              </span>
            </div>

            {/* 登录态：这是「能不能用」的主结论 */}
            <div className="min-w-[9rem] max-w-[13rem] flex-1">
              {byKey.get('login') && (
                <CellText cell={byKey.get('login')!.cell(row, props.queryErrors, props.featureOn)} />
              )}
            </div>

            {/* 资产：数字放大，单位与说明留给 sub */}
            <div className="min-w-[6rem]">
              {byKey.get('credit') && (
                <CellText
                  strong
                  cell={byKey.get('credit')!.cell(row, props.queryErrors, props.featureOn)}
                />
              )}
            </div>

            {/* 待办：临期与签到，两个都带状态色 */}
            <div className="hidden min-w-[7rem] md:block">
              {byKey.get('expiring') && <CellText cell={byKey.get('expiring')!.cell(row, props.queryErrors, props.featureOn)} />}
            </div>
            <div className="min-w-[6rem]">
              {byKey.get('checkin') && (
                <CellText cell={byKey.get('checkin')!.cell(row, props.queryErrors, props.featureOn)} />
              )}
            </div>

            <div className="ml-auto shrink-0">
              <RowActions
                row={row}
                isCurrent={isCurrent}
                switchable={canSwitchAccount}
                canSwitch={props.canSwitch(row)}
                canRestore={props.canRestore(row)}
                busy={props.busy}
                onSwitch={() => props.onSwitch(row)}
                onRestore={() => props.onRestore(row)}
                onToggleEnabled={() => props.onToggleEnabled(row)}
                onDelete={() => props.onDelete(row)}
              />
            </div>
          </li>
        );
      })}
    </ul>
  );
}
