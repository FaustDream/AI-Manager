// 账号列表（非表格）：按平台分组，每组可有自己的展示版式。
//
// 为什么不用 table：这个页面每天的动作是「扫一眼哪个号要处理」，表头 + 边框 + 列宽
// 把注意力分给了结构本身。平台分组把同类账号收在一起，组头说清这一组的积分口径，
// 组内既可以是行列表，也可以是卡片（额度型平台）。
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
import { groupAccounts, type AccountGroup } from './platform-presentation';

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
  /** 分组块拖拽：与账号拖拽同一条落库路径，但落点按 data-group 判定 */
  groupDragging: string | null;
  groupDropAt: { key: string; before: boolean } | null;
  startGroupDrag: (
    event: React.PointerEvent<HTMLButtonElement>,
    key: string,
    label: string,
  ) => void;
  moveGroup: (key: string, delta: number) => void;
  onSwitch: (row: AccountView) => void;
  onRestore: (row: AccountView) => void;
  onToggleEnabled: (row: AccountView) => void;
  onDelete: (row: AccountView) => void;
  loading: boolean;
}

function groupBadge(row: AccountView, props: AccountListProps): Badge | undefined {
  const isCurrent = props.currentSet.has(row.iid);
  if (isCurrent) {
    return { text: '当前登录', tone: 'ok', title: '客户端此刻登录的就是这个账号' };
  }
  if (
    row.platform === 'workbuddy' &&
    props.canJudgeSwitch &&
    props.canSwitch(row) &&
    !props.switchableSet.has(row.iid) &&
    row.source === WEB_LOGIN_SOURCE
  ) {
    return {
      text: '仅网页登录',
      tone: 'muted',
      title:
        `凭据来自网页登录：${webLoginUsable(row)}照常可用，` +
        '只有「切换客户端登录态」做不了。要能切，需在客户端里登录一次这个账号',
    };
  }
  return undefined;
}

function BadgeView({ badge }: { badge?: Badge }) {
  if (!badge) return null;
  return (
    <Hint content={badge.title}>
      <span
        className={cn(
          'shrink-0 rounded-full px-2 py-0.5 text-[11px] leading-none',
          badge.tone === 'ok' ? 'bg-ok/10 text-ok' : 'bg-hover text-muted',
        )}
      >
        {badge.text}
      </span>
    </Hint>
  );
}

function DragHandle({
  row,
  props,
}: {
  row: AccountView;
  props: AccountListProps;
}) {
  return (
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
  );
}

function GroupHeader({ group, props }: { group: AccountGroup; props: AccountListProps }) {
  const dragging = props.groupDragging === group.key;
  const dropBefore = props.groupDropAt?.key === group.key && props.groupDropAt.before;
  const dropAfter = props.groupDropAt?.key === group.key && !props.groupDropAt.before;
  return (
    <div
      className={cn(
        'flex flex-wrap items-center gap-x-2 gap-y-1 rounded-lg px-1 pb-2 pt-1 transition-opacity duration-[var(--dur-1)]',
        dragging && 'opacity-40',
        (dropBefore || dropAfter) && 'bg-accent-soft/40',
      )}
      style={
        dropBefore
          ? { boxShadow: 'inset 0 2px 0 var(--color-accent)' }
          : dropAfter
            ? { boxShadow: 'inset 0 -2px 0 var(--color-accent)' }
            : undefined
      }
    >
      <button
        type="button"
        className="cursor-grab select-none rounded-sm px-0.5 text-xs text-muted/40 transition-colors duration-[var(--dur-1)] hover:text-muted focus-visible:text-muted"
        onPointerDown={(e) => props.startGroupDrag(e, group.key, group.label)}
        onKeyDown={(e) => {
          if (!e.altKey || (e.key !== 'ArrowUp' && e.key !== 'ArrowDown')) return;
          e.preventDefault();
          props.moveGroup(group.key, e.key === 'ArrowUp' ? -1 : 1);
        }}
        style={{ touchAction: 'none' }}
        title="拖动分组调整位置；键盘：Alt+↑ 上移 / Alt+↓ 下移"
        aria-label={`调整「${group.label}」分组的位置：拖动，或按 Alt+↑ / Alt+↓`}
      >
        ⠿
      </button>
      <span className={cn('h-2 w-2 shrink-0 rounded-full', group.presentation.dot)} aria-hidden />
      <h2 className="text-sm font-semibold tracking-tight text-fg">{group.label}</h2>
      <span className="text-xs tabular-nums text-muted">{group.rows.length} 个账号</span>
      <span className="mx-1 h-3 w-px bg-line" aria-hidden />
      <span className="text-xs text-muted">{group.presentation.creditLabel}</span>
    </div>
  );
}

/**
 * 额度型平台的配额进度条：每个模型一条，剩余越少越警示。
 * 进度条自带流光，是为了让「正在消耗」这件事在扫读时更显眼，
 * 而不是一排静态色块；数值仍以「剩 X%」为准，动画不承载信息。
 */
function QuotaBars({ quota }: { quota: Record<string, number> }) {
  const items = Object.entries(quota);
  if (items.length === 0) {
    return <span className="text-xs text-muted">还没有配额数据，点「签到 · 积分」拉一次</span>;
  }
  return (
    <div className="flex flex-col gap-1.5">
      {items.map(([name, used]) => {
        const left = Math.max(0, Math.min(100, 100 - used));
        const tone = left <= 10 ? 'bad' : left <= 30 ? 'warn' : 'ok';
        return (
          <div key={name} className="min-w-0">
            <div className="flex items-baseline justify-between gap-2 text-[11px] leading-tight">
              <span className="truncate text-fg2" title={name}>
                {name}
              </span>
              <span className="shrink-0 tabular-nums text-muted">剩 {left.toFixed(0)}%</span>
            </div>
            <div className="mt-1 h-1.5 overflow-hidden rounded-full bg-line">
              <div
                className={cn('quota-bar h-full rounded-full', `quota-bar-${tone}`)}
                style={{ width: `${left}%` }}
              />
            </div>
          </div>
        );
      })}
    </div>
  );
}

function RowActionsFor({ row, props }: { row: AccountView; props: AccountListProps }) {
  return (
    <RowActions
      row={row}
      isCurrent={props.currentSet.has(row.iid)}
      switchable={props.switchableSet.has(row.iid)}
      canSwitch={props.canSwitch(row)}
      canRestore={props.canRestore(row)}
      busy={props.busy}
      onSwitch={() => props.onSwitch(row)}
      onRestore={() => props.onRestore(row)}
      onToggleEnabled={() => props.onToggleEnabled(row)}
      onDelete={() => props.onDelete(row)}
    />
  );
}

function rowState(row: AccountView, props: AccountListProps) {
  const isDragging = props.dragging === row.iid;
  const dropBefore = props.dropAt?.iid === row.iid && props.dropAt.before;
  const dropAfter = props.dropAt?.iid === row.iid && !props.dropAt.before;
  const selectedRow = props.selected === row.iid;
  const dim = !row.enabled;
  return {
    isDragging,
    dropBefore,
    dropAfter,
    selectedRow,
    dim,
    dropStyle:
      dropBefore
        ? { boxShadow: 'inset 0 2px 0 var(--color-accent)' }
        : dropAfter
          ? { boxShadow: 'inset 0 -2px 0 var(--color-accent)' }
          : undefined,
  };
}

export function AccountList(props: AccountListProps) {
  const { rows, loading } = props;

  // 列定义只取一次：cell 是纯函数，取值不产生副作用
  const byKey = useMemo(() => new Map(COLUMNS.map((col) => [col.key, col])), []);
  const groups = useMemo(() => groupAccounts(rows), [rows]);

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

  const cell = (key: string, row: AccountView) =>
    byKey.get(key)?.cell(row, props.queryErrors, props.featureOn);

  return (
    <div className="flex flex-col gap-5" aria-label="账号列表">
      {groups.map((group) => (
        <section key={group.key} data-group={group.key} className="min-w-0">
          <GroupHeader group={group} props={props} />

          <ul className="grid grid-cols-1 gap-3 md:grid-cols-2 xl:grid-cols-3" aria-label={`${group.label}账号`}>
            {group.rows.map((row) => {
              const state = rowState(row, props);
              const badge = groupBadge(row, props);
              return (
                <li
                  key={row.iid}
                  data-iid={row.iid}
                  data-platform={group.key}
                  className={cn(
                    'group relative flex flex-col gap-2.5 rounded-xl border border-line bg-bg p-3.5',
                    'shadow-card account-card transition-[background-color,box-shadow,opacity] duration-[var(--dur-1)]',
                    'hover:bg-hover/60',
                    state.selectedRow && 'bg-accent-soft/60 ring-1 ring-accent/25',
                    props.switchingIid === row.iid && 'switch-pending',
                    props.switchedIid === row.iid && 'switch-flash',
                    state.isDragging && 'opacity-40',
                    state.dim && 'opacity-60',
                  )}
                  style={state.dropStyle}
                >
                  <div className="flex items-start gap-2">
                    <DragHandle row={row} props={props} />
                    <div className="min-w-0 flex-1">
                      <div className="flex min-w-0 flex-wrap items-center gap-1.5">
                        <CellText
                          cell={{ text: row.name, title: row.source ? `凭据来源：${row.source}` : undefined }}
                          onOpen={() => props.onSelect(row.iid)}
                          openLabel={`打开「${row.name}」的账号详情`}
                        />
                        <BadgeView badge={badge} />
                        {!row.enabled && (
                          <span className="shrink-0 rounded-full bg-hover px-2 py-0.5 text-[11px] leading-none text-muted">
                            已停用
                          </span>
                        )}
                      </div>
                      <span className="block truncate text-xs text-muted">
                        {row.platform_label}
                        {row.note ? ` · ${row.note}` : ''}
                      </span>
                    </div>
                    <RowActionsFor row={row} props={props} />
                  </div>

                  {group.key === 'zcode' ? (
                    /* 额度型平台没有「积分到期」与「签到」这两件事：只留登录态，
                       配额按模型逐条画进度条，所有窗口一眼看全。 */
                    <div className="flex flex-col gap-2 border-t border-line pt-2.5">
                      <div className="min-w-0">
                        <div className="text-[10px] uppercase tracking-wide text-muted">登录态</div>
                        {cell('login', row) && <CellText cell={cell('login', row)!} />}
                      </div>
                      <div className="min-w-0">
                        <div className="mb-1 text-[10px] uppercase tracking-wide text-muted">
                          {group.presentation.creditLabel}
                        </div>
                        <QuotaBars quota={row.quota ?? {}} />
                      </div>
                    </div>
                  ) : (
                    <div className="grid grid-cols-2 gap-x-3 gap-y-2 border-t border-line pt-2.5">
                      <div className="min-w-0">
                        <div className="text-[10px] uppercase tracking-wide text-muted">登录态</div>
                        {cell('login', row) && <CellText cell={cell('login', row)!} />}
                      </div>
                      <div className="min-w-0">
                        <div className="text-[10px] uppercase tracking-wide text-muted">
                          {group.presentation.creditLabel}
                        </div>
                        {cell('credit', row) && <CellText strong cell={cell('credit', row)!} />}
                      </div>
                      <div className="min-w-0">
                        <div className="text-[10px] uppercase tracking-wide text-muted">最近到期</div>
                        {cell('expiring', row) && <CellText cell={cell('expiring', row)!} />}
                      </div>
                      <div className="min-w-0">
                        <div className="text-[10px] uppercase tracking-wide text-muted">签到</div>
                        {cell('checkin', row) && <CellText cell={cell('checkin', row)!} />}
                      </div>
                    </div>
                  )}
                </li>
              );
            })}
          </ul>
        </section>
      ))}
    </div>
  );
}
