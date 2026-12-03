// 账号列表（非表格）：按平台分组，每组可有自己的展示版式。
//
// 为什么不用 table：这个页面每天的动作是「扫一眼哪个号要处理」，表头 + 边框 + 列宽
// 把注意力分给了结构本身。平台分组把同类账号收在一起，组头说清这一组的积分口径，
// 组内既可以是行列表，也可以是卡片（额度型平台）。
// 字段数据仍来自 columns.ts：格式化、健康装饰与排序口径只有一份，不另写一套。
//
// 拖拽排序、选中态、详情入口与操作列的行为与表格版完全一致：
// 这只是换了一层皮，不是换一套交互。
import { useMemo, type ReactNode } from 'react';
import { useQueries } from '@tanstack/react-query';
import { Hint } from '@/components/ui';
import { cn } from '@/components/ui/button';
import { SkeletonBlock } from '@/components/ui/form';
import { ICONS, type IconName } from '@/components/ui/icons';
import { queryCmd } from '@/lib/cmd';
import { daysUntil, fmtDay } from '@/lib/format';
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

/* 状态色统一从令牌派生：浅底 + 同色描边，扫读时靠形状/图标而不只靠颜色。 */
const TONE_SURFACE: Record<string, string> = {
  ok: 'bg-ok/10 text-ok ring-ok/20',
  warn: 'bg-warn/10 text-warn ring-warn/20',
  bad: 'bg-bad/10 text-bad ring-bad/20',
  muted: 'bg-hover text-fg2 ring-line',
};

/**
 * 指标容器：一个数据一个，宽度随内容走，放不下由父级 flex-wrap 换行。
 *
 * 为什么不再用等宽网格：字段长短差得多（积分是五位数、签到只有三个字），
 * 等宽格会把「已签到」撑成和积分一样宽，卡片里全是空白的格子；
 * 让容器自己收边，卡片反而更紧凑，也不会为了对齐把字挤成省略号。
 *
 * 状态一律用文字表达，不再挂图标：登录态/签到同时给标签和结论配勾，
 * 同一件事在一格里被画了两遍，扫读时反而要分辨哪个勾才是结论。
 */
function Stat({
  label,
  value,
  tone,
  emphasis,
  title,
  children,
  className,
}: {
  label?: string;
  value?: string;
  tone?: Cell['tone'];
  /** 数值型字段放大一号：扫读时先看数字，再看说明 */
  emphasis?: boolean;
  title?: string;
  children?: ReactNode;
  className?: string;
}) {
  const body = (
    <span
      className={cn(
        'inline-flex max-w-full items-baseline gap-1.5 rounded-lg bg-card/70 px-2.5 ring-1 ring-inset ring-line/70',
        // 放大号的数字自带更高的行盒，纵向内边距要收一档，
        // 否则同一排里「积分」比其他格子高 4px，顶边一眼就看出来没对齐
        emphasis ? 'py-1' : 'py-1.5',
        className,
      )}
    >
      {label && <span className="shrink-0 text-xs leading-none text-muted">{label}</span>}
      {value !== undefined && (
        <span
          className={cn(
            'min-w-0 truncate tabular-nums leading-none',
            emphasis ? 'text-lg font-semibold tracking-tight' : 'text-md font-medium',
            TONE_TEXT[tone ?? ''] ?? 'text-fg',
          )}
        >
          {value}
        </span>
      )}
      {children}
    </span>
  );
  return title ? (
    <Hint content={title} wide focusable={false}>
      {body}
    </Hint>
  ) : (
    body
  );
}

/** 签到结论的文字面：单元格只给图标，卡片这里必须落成一句话，不画勾。 */
function checkinText(cell?: Cell): string | undefined {
  if (!cell) return undefined;
  if (cell.text) return cell.text;
  if (cell.tone === 'ok') return '已签到';
  if (cell.tone === 'warn') return '待签到';
  // 没有 tone 也没有文字 = 这个平台没有签到玩法（列定义里已整格留空），不占位
  return cell.tone === 'muted' ? '待查询' : undefined;
}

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
            <span className={cn('truncate', strong && 'text-lg font-semibold tabular-nums')}>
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
  /** 只重扫客户端取最新 token 与到期时间，不自行续期 */
  onRefreshTokenExpiry: (row: AccountView) => void;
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
          'shrink-0 rounded-full px-2 py-1 text-xs font-medium leading-none ring-1 ring-inset',
          TONE_SURFACE[badge.tone],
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
      <h2 className="text-md font-semibold tracking-tight text-fg">{group.label}</h2>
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
            <div className="flex items-baseline justify-between gap-2 text-xs leading-tight">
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
      canRefreshToken={row.login?.switchable === true}
      busy={props.busy}
      onSwitch={() => props.onSwitch(row)}
      onRestore={() => props.onRestore(row)}
      onRefreshTokenExpiry={() => props.onRefreshTokenExpiry(row)}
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

/**
 * Token 有效期：只给「完整凭据 + 平台可写回」的账号显示。
 * 与凭据到期分开读——这里只认 token 自带的 exp，刷新也只是重扫客户端取最新值。
 *
 * 返回文字而不是直接渲染容器：它要和凭据形态挤在同一行里（同一行、两段文字），
 * 再套一个胶囊就会变成「一个胶囊里装另一个胶囊」。
 */
function tokenState(token: { value: number | null | undefined; error: boolean }): {
  text: string;
  tone: Cell['tone'];
  title: string;
} {
  const expiry = token.value;
  const days = daysUntil(expiry ?? null);
  const text = token.error
    ? 'Token 待查询'
    : expiry === undefined
      ? 'Token 读取中'
      : expiry === null
        ? 'Token 无到期'
        : days === null
          ? `Token ${fmtDay(expiry)}`
          : days < 0
            ? `Token 已过期 ${Math.abs(days)} 天`
            : `Token 剩 ${days} 天`;
  const tone: Cell['tone'] =
    token.error || (days !== null && days >= 0 && days <= 3)
      ? 'warn'
      : days !== null && days < 0
        ? 'bad'
        : 'muted';
  const title = token.error
    ? '读取失败：后端还没有注册 account_token_expiry，重启后端后再试'
    : '从 token 自身的 exp 读取。刷新只重扫客户端取最新 token，不会自己续期；到期后需在客户端重新登录。';
  return { text, tone, title };
}

export function AccountList(props: AccountListProps) {
  const { rows, loading } = props;

  // 列定义只取一次：cell 是纯函数，取值不产生副作用
  const byKey = useMemo(() => new Map(COLUMNS.map((col) => [col.key, col])), []);
  const groups = useMemo(() => groupAccounts(rows), [rows]);
  // 只对可切换账号读 token 的 exp；与详情共用同一个查询键，刷新后一起失效。
  const tokenQueries = useQueries({
    queries: rows.map((row) => ({
      queryKey: ['token-expiry', row.iid],
      queryFn: () => queryCmd('account_token_expiry', { iid: row.iid }),
      enabled: row.login?.switchable === true,
      staleTime: 30_000,
      retry: false,
    })),
  });
  const tokenExpiryOf = (
    iid: string,
  ): { value: number | null | undefined; error: boolean } => {
    const at = rows.findIndex((row) => row.iid === iid);
    const query = tokenQueries[at];
    if (!query) return { value: undefined, error: false };
    // 命令没注册（后端未重启）会进 error；真正的「平台未提供」是 data === null。
    return { value: query.data ?? null, error: query.isError };
  };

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
              const loginCell = cell('login', row);
              const creditCell = cell('credit', row);
              const expiringCell = cell('expiring', row);
              const checkinCell = cell('checkin', row);
              // 凭据形态取 row.login.shape，不取 loginCell.sub：
              // sub 会被健康装饰改写成「已停用 / 最近失败…」，那是状态不是凭据形态，
              // 混进「会话档案 · Token 剩 26 天」这一行会读成「这个号是已停用档案」。
              const shape = row.login?.shape.label;
              const token = row.login?.switchable ? tokenState(tokenExpiryOf(row.iid)) : null;
              const checkin = checkinText(checkinCell);
              return (
                <li
                  key={row.iid}
                  data-iid={row.iid}
                  data-platform={group.key}
                  className={cn(
                    'group relative flex flex-col gap-3 rounded-xl border border-line bg-bg p-4',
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
                  <div className="flex items-start gap-2.5">
                    <DragHandle row={row} props={props} />
                    <div
                      className="grid h-9 w-9 shrink-0 place-items-center rounded-xl bg-accent-soft/70 text-sm font-semibold text-accent-strong ring-1 ring-accent/10"
                      aria-hidden
                    >
                      {row.name.slice(0, 1)}
                    </div>
                    <div className="min-w-0 flex-1">
                      <div className="flex min-w-0 flex-wrap items-center gap-1.5">
                        <CellText
                          cell={{ text: row.name, title: row.source ? `凭据来源：${row.source}` : undefined }}
                          onOpen={() => props.onSelect(row.iid)}
                          openLabel={`打开「${row.name}」的账号详情`}
                        />
                        {badge?.text !== '当前登录' && <BadgeView badge={badge} />}
                        {!row.enabled && (
                          <span className="shrink-0 rounded-full bg-hover px-2 py-1 text-xs font-medium leading-none text-fg2 ring-1 ring-inset ring-line">
                            已停用
                          </span>
                        )}
                      </div>
                      {row.note && (
                        <span className="mt-1 block truncate text-xs text-muted" title={row.note}>
                          {row.note}
                        </span>
                      )}
                    </div>
                    <RowActionsFor row={row} props={props} />
                  </div>

                  {/* 状态行：登录结论 + 凭据形态/Token 挤一排，宽度随内容。
                      两行分开而不是一路 wrap：字段长短差太多，放任自动换行会让
                      「积分」有时落第一行、有时落第二行，同组卡片高度参差。 */}
                  <div className="flex flex-col gap-2 border-t border-line pt-3">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <Stat
                        label="登录态"
                        value={loginCell?.text}
                        tone={loginCell?.tone}
                        title={loginCell?.title}
                      />
                      {(shape || token) && (
                        <Stat
                          title={[shape ? `凭据形态：${shape}` : '', token?.title ?? '']
                            .filter(Boolean)
                            .join('\n')}
                        >
                          {shape && (
                            <span className="text-xs leading-none text-muted">{shape}</span>
                          )}
                          {shape && token && (
                            <span aria-hidden className="text-xs leading-none text-muted/50">
                              ·
                            </span>
                          )}
                          {token && (
                            <span
                              className={cn(
                                'text-xs font-medium leading-none',
                                TONE_TEXT[token.tone ?? 'muted'],
                              )}
                            >
                              {token.text}
                            </span>
                          )}
                        </Stat>
                      )}
                    </div>

                    {/* 数据行：积分领读，签到与到期跟在后面。
                        额度型平台整行不出现——它没有积分/签到/到期这三件事，
                        配额已经由下面的进度条说全。 */}
                    {group.key !== 'zcode' && (
                      <div className="flex flex-wrap items-center gap-1.5">
                        <Stat
                          label={group.presentation.creditLabel}
                          value={creditCell?.text}
                          tone={creditCell?.tone}
                          emphasis
                          title={creditCell?.title}
                        />
                        {checkin && (
                          <Stat
                            label="签到"
                            value={checkin}
                            tone={checkinCell?.tone}
                            title={checkinCell?.title}
                          />
                        )}
                        <Stat
                          label="最近到期"
                          value={expiringCell?.text}
                          tone={expiringCell?.tone}
                          title={expiringCell?.title}
                        />
                      </div>
                    )}

                    {group.key === 'zcode' && (
                      /* 额度型平台没有「积分到期」与「签到」：配额按模型逐条画进度条，
                         是唯一必须占满整行的一块。 */
                      <div className="min-w-0 rounded-xl bg-card/70 px-3 py-2.5 ring-1 ring-line/70">
                        <div className="flex items-center justify-between text-xs text-muted">
                          <span className="truncate">{group.presentation.creditLabel}</span>
                          <span>按模型</span>
                        </div>
                        <div className="mt-2">
                          <QuotaBars quota={row.quota ?? {}} />
                        </div>
                      </div>
                    )}
                  </div>
                </li>
              );
            })}
          </ul>
        </section>
      ))}
    </div>
  );
}
