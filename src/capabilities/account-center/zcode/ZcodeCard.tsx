// ZCode 账号卡：一张卡 = 账号库里的一条登录。额度按套餐逐行画「已用」进度条，
// 右侧是这张卡自己的动作（领取 / 刷新额度 / 改名 / 删除 / 切换）。
//
// 卡片不自己发命令：忙碌锁一组只有一个（一次只能跑一个动作），动作统一由 ZcodeGroup
// 经回调执行；这里只管「什么状态下可点、点了长什么样」，外加改名弹窗。
import { useId, useRef, useState } from 'react';
import { ArrowLeftRight, FileText, Gauge, Pencil, X } from 'lucide-react';
import { Button, cn, Dialog, Field, Hint, Input, Meter, Tag, Tooltip } from '@/components/ui';
import type { AccountView, ClaimPlan, ZcodePlanQuota, ZcodeState } from '@/lib/types';
import {
  expiryTone,
  fmtDateTime,
  fmtQuotaPair,
  fmtResetAt,
  isLegacyZcodeRow,
  planTitle,
  quotaNote,
  quotaOf,
  quotaUsage,
  zcodeDisplayName,
  zcodeEditionLabel,
} from './zcode-format';

export interface ZcodeCardProps {
  row: AccountView;
  /** ZCode 当前的运行 / 登录现状；还没读到或读取失败时传 null，「当前」标记与切换都先按不可用处理 */
  state: ZcodeState | null;
  /** 当前可领的套餐（「刷新资格」查到的）；非空时卡片上给出「领取」按钮 */
  claimPlans?: ClaimPlan[];
  /** 直接领取首个可领套餐，仍走验证码弹窗 */
  onClaim: (row: AccountView, plan: ClaimPlan) => void;
  /** 验证码队列里还有请求：一次只处理一个，领取按钮先禁用，避免连点排队 */
  claimBusy: boolean;
  /** 本组正在跑的动作键（`quota:<iid>` / `switch:<iid>` …）；非空 = 有动作在跑，按钮全部禁用 */
  busyKey?: string | null;
  onRefreshQuota: (row: AccountView) => void;
  /** 返回是否保存成功：失败时命令层已弹提示，弹窗留着让用户接着改 */
  onRename: (row: AccountView, alias: string) => Promise<boolean>;
  onDelete: (row: AccountView) => void;
  onSwitch: (row: AccountView) => void;
  /** 打开账号详情（领取记录、积分批次都在那里看）；不传就不画这个入口 */
  onOpenDetail?: (row: AccountView) => void;
  className?: string;
}

/** 图标按钮：与账号卡片的动作条同一套冷淡样式（`account-action` 关掉跟随光晕）。 */
const ACTION_CLASS =
  'account-action h-6 w-6 rounded-md border-transparent bg-transparent px-0 text-fg2 shadow-none enabled:hover:bg-hover enabled:hover:text-fg';

/** 超过这个长度的文本在卡片宽度下会被截断，才值得挂悬停补全；短文本不带气泡。 */
const TRUNCATE_AT = 20;

function Truncated({ text, className }: { text: string; className: string }) {
  return text.length > TRUNCATE_AT ? (
    <Hint content={text} focusable={false} className={className}>
      {text}
    </Hint>
  ) : (
    <span className={className}>{text}</span>
  );
}

/** 一个套餐一块：标签、进度条、数值各占一行。三列窄卡下不再横排挤成一条。 */
function PlanRow({ plan }: { plan: ZcodePlanQuota }) {
  const { percent, tone } = quotaUsage(plan);
  // 条与文字统一说「剩余」：用完就是空槽，与 WorkBuddy 的额度条同一个语义。
  // quotaUsage 的 tone 阈值按已用算（90% 已用 = 10% 剩余），与剩余口径对称，可直接沿用。
  const left = percent === null ? null : 100 - percent;
  // 套餐名比档位更能区分额度池：活动套餐与基础套餐的档位一样，只看档位分不出哪行是哪份
  const label = plan.name.trim() || plan.tier.trim();
  return (
    <div className="flex flex-col gap-1 py-0.5">
      <div className="flex min-w-0 items-baseline justify-between gap-2">
        <div className="flex min-w-0 items-baseline gap-1.5">
          {label && <Truncated text={label} className="min-w-0 truncate font-medium text-fg" />}
          {plan.model && (
            <Truncated text={plan.model} className="shrink-0 text-xs text-muted" />
          )}
        </div>
        <span className="shrink-0 text-xs tabular-nums text-muted">{fmtResetAt(plan.resets_at)}</span>
      </div>
      {/* 进度条只表达剩余长短，数值交给下面一行 */}
      <Meter
        value={left}
        tone={tone}
        size="md"
        label={`${label || planTitle(plan)}${plan.model ? ` ${plan.model}` : ''} 剩余额度`}
      />
      <div className="flex min-w-0 items-baseline justify-between gap-2">
        <span className="text-xs tabular-nums text-fg2">{fmtQuotaPair(plan.used, plan.total, plan.unit)}</span>
        <span className="text-xs font-medium tabular-nums text-fg">
          {left === null ? '未知' : `剩 ${left}%`}
        </span>
      </div>
    </div>
  );
}

function RenameDialog({
  row,
  name,
  saving,
  onClose,
  onSave,
}: {
  row: AccountView;
  name: string;
  saving: boolean;
  onClose: () => void;
  onSave: (alias: string) => Promise<boolean>;
}) {
  const [alias, setAlias] = useState(row.alias?.trim() ?? '');
  const inputId = useId();
  // 回车与「保存」按钮走同一条路：按住回车不放不能连发两次保存
  const inFlight = useRef(false);
  const save = async () => {
    if (inFlight.current) return;
    inFlight.current = true;
    try {
      if (await onSave(alias.trim())) onClose();
    } finally {
      inFlight.current = false;
    }
  };

  return (
    <Dialog
      open
      title={`改名 · ${name}`}
      subtitle="只改账号库里的显示名，不影响登录身份。"
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" onClick={onClose} disabled={saving}>
            取消
          </Button>
          <Button variant="primary" onClick={() => void save()} loading={saving}>
            保存
          </Button>
        </>
      }
    >
      <Field label="别名" hint="留空则恢复显示原始昵称；最多 40 个字符。" htmlFor={inputId}>
        <Input
          id={inputId}
          value={alias}
          maxLength={40}
          onChange={(e) => setAlias(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') void save();
          }}
          className="max-w-none"
        />
      </Field>
    </Dialog>
  );
}

export function ZcodeCard({
  row,
  state,
  claimPlans,
  onClaim,
  claimBusy,
  busyKey,
  onRefreshQuota,
  onRename,
  onDelete,
  onSwitch,
  onOpenDetail,
  className,
}: ZcodeCardProps) {
  const [renaming, setRenaming] = useState(false);
  const legacy = isLegacyZcodeRow(row);
  const name = zcodeDisplayName(row);
  const edition = zcodeEditionLabel(row);
  const active = !!state && state.active_iid === row.iid;
  const locked = !!busyKey;
  const expiry = expiryTone(row.expires_at);
  const quota = quotaOf(row);
  const note = quotaNote(quota);

  return (
    <div
      className={cn(
        'account-card flex min-w-0 flex-col gap-2 rounded-xl border border-line bg-bg p-3 shadow-card',
        className,
      )}
    >
      <div className="flex min-w-0 items-start gap-2">
        <div className="min-w-0 flex-1">
          <div className="flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-1">
            <Truncated text={name} className="min-w-0 truncate text-md font-semibold text-fg" />
            {edition && <Tag tone="muted">{edition}</Tag>}
            {active && (
              <Tag tone="accent" dot>
                当前
              </Tag>
            )}
            {legacy && <Tag tone="muted">旧记录</Tag>}
            {/* 停用只挡自动任务（自动领取），手动切换与刷新照常；和其余平台的卡片一样标出来 */}
            {!row.enabled && <Tag tone="muted">已停用</Tag>}
          </div>
          <p
            className={cn(
              'mt-1 text-xs',
              expiry === 'bad' && 'text-bad-strong',
              expiry === 'warn' && 'text-warn',
              !expiry && 'text-fg2',
            )}
          >
            {row.expires_at == null ? '有效期未知' : `有效期至 ${fmtDateTime(row.expires_at)}`}
            {/* 颜色之外的第二重线索：7 天内到期不能只靠一个琥珀色 */}
            {expiry === 'bad' && '（已过期）'}
            {expiry === 'warn' && '（7 天内到期）'}
          </p>
          {legacy && (
            <p className="mt-1 text-xs text-muted">这条记录识别不出登录身份，确认不用后可以删除。</p>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-1">
          {onOpenDetail && (
            <Tooltip content="账号详情">
              <Button
                size="sm"
                aria-label={`打开「${name}」的账号详情`}
                className={ACTION_CLASS}
                disabled={locked}
                onClick={() => onOpenDetail(row)}
              >
                <FileText size={14} />
              </Button>
            </Tooltip>
          )}
          <Tooltip content="刷新额度">
            <Button
              size="sm"
              aria-label={`刷新「${name}」的额度`}
              className={ACTION_CLASS}
              loading={busyKey === `quota:${row.iid}`}
              disabled={locked || legacy}
              onClick={() => onRefreshQuota(row)}
            >
              <Gauge size={14} />
            </Button>
          </Tooltip>
          <Tooltip content="改名">
            <Button
              size="sm"
              aria-label={`给「${name}」改名`}
              className={ACTION_CLASS}
              loading={busyKey === `rename:${row.iid}`}
              disabled={locked}
              onClick={() => setRenaming(true)}
            >
              <Pencil size={14} />
            </Button>
          </Tooltip>
          <Tooltip content="删除">
            <Button
              size="sm"
              aria-label={`从账号库移除「${name}」`}
              className={cn(ACTION_CLASS, 'text-bad')}
              loading={busyKey === `delete:${row.iid}`}
              disabled={locked}
              onClick={() => onDelete(row)}
            >
              <X size={14} />
            </Button>
          </Tooltip>
          {claimPlans && claimPlans.length > 0 && (
            <Button
              size="sm"
              variant="soft"
              // 验证码一次只处理一个：队列里还有请求时先禁用，避免连点多张卡排出一串弹窗
              disabled={locked || claimBusy}
              onClick={() => onClaim(row, claimPlans[0])}
            >
              领取
            </Button>
          )}
          <Button
            size="sm"
            variant="soft"
            className="ml-1"
            loading={busyKey === `switch:${row.iid}`}
            // 读不到运行现状时判断不了「要不要先关客户端」，宁可先不给切
            disabled={locked || active || legacy || !state}
            onClick={() => onSwitch(row)}
          >
            <ArrowLeftRight size={14} />
            {active ? '当前登录' : '切换'}
          </Button>
        </div>
      </div>

      {/* 旧记录没有可读的额度，也不再让人去刷：只留上面那句说明 */}
      {!legacy && (
        <div className="min-w-0 rounded-md bg-card/70 px-3 py-2 ring-1 ring-line/70">
          <div className="flex items-center justify-between gap-2 text-xs text-muted">
            {/* 写明口径：条与百分比、下面的「已用/总量」都是已用，不是剩余 */}
            <span>已用额度</span>
            {quota?.refreshed_at ? <span>更新于 {fmtDateTime(quota.refreshed_at)}</span> : null}
          </div>
          {note ? (
            <p className={cn('mt-2 text-xs', quota?.error ? 'text-bad-strong' : 'text-muted')}>{note}</p>
          ) : (
            <div className="mt-2 flex flex-col gap-2">
              {quota?.plans.map((plan, index) => (
                <PlanRow key={`${plan.name}-${index}`} plan={plan} />
              ))}
            </div>
          )}
        </div>
      )}

      {renaming && (
        <RenameDialog
          row={row}
          name={name}
          saving={busyKey === `rename:${row.iid}`}
          onClose={() => setRenaming(false)}
          onSave={(alias) => onRename(row, alias)}
        />
      )}
    </div>
  );
}
