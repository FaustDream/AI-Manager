// 订单筛选条：关键词 / 年份 / 业务线 / 归一状态 / 平台。
//
// 只表达筛选条件，不发请求；筛选后的统计与表格由页面算。
//
// 一行里三组东西（搜索、范围、状态、平台）用细分隔线分开：分组靠留白和线条表达，
// 不额外加「状态：」「平台：」这类标签——标签会把一行挤成两行，而 chip 本身已经自解释。
// 状态 chip 带上单数：点之前就知道会剩下多少单，不用点完再看结果。

import { Search, ShoppingBag } from 'lucide-react';
import { Button, Input, Picker, cn } from '@/components/ui';
import type { OrderState, PlatformInfo } from '@/lib/types';
import { STATE_COLOR } from './charts';
import { STATE_FILTER_OPTIONS } from './stats';
import type { BizScope } from './overview-model';

// 共享 Button 自带悬停上浮与按下缩放；本页按统一 brief 收敛为纯颜色反馈。
// 与 page.tsx / filters.tsx 用同一份覆盖串，不改共享组件与其他页面。
const FLAT_BUTTON =
  'transition-colors duration-[var(--dur-1)] enabled:hover:translate-y-0 enabled:active:translate-y-0 enabled:active:scale-100';

function Divider() {
  return <span aria-hidden className="h-5 w-px shrink-0 bg-line" />;
}

export function OrderFilters({
  keyword,
  onKeyword,
  year,
  onYear,
  years,
  states,
  onStates,
  stateCounts,
  biz,
  onBiz,
  platforms,
  onPlatforms,
  platformOptions,
  month,
  onMonth,
  onReset,
}: {
  keyword: string;
  onKeyword: (value: string) => void;
  year: string;
  onYear: (value: string) => void;
  years: string[];
  states: OrderState[];
  onStates: (value: OrderState[]) => void;
  /** 各状态的单数（不受状态筛选影响），显示在 chip 里 */
  stateCounts?: Record<OrderState, number>;
  biz: BizScope;
  onBiz: (value: BizScope) => void;
  platforms: string[];
  onPlatforms: (value: string[]) => void;
  platformOptions: PlatformInfo[];
  /** 已锁定月份 `YYYY-MM`，空串表示不限 */
  month: string;
  onMonth: (value: string) => void;
  onReset: () => void;
}) {
  const toggleState = (state: OrderState) => {
    onStates(states.includes(state) ? states.filter((item) => item !== state) : [...states, state]);
  };
  const togglePlatform = (platform: string) => {
    onPlatforms(
      platforms.includes(platform)
        ? platforms.filter((item) => item !== platform)
        : [...platforms, platform],
    );
  };
  const dirty =
    keyword.trim() !== '' ||
    year !== '' ||
    biz !== 'all' ||
    states.length > 0 ||
    platforms.length > 0 ||
    month !== '';

  return (
    <div className="flex flex-wrap items-center gap-2 pb-1">
      <div className="relative">
        <Search
          size={13}
          aria-hidden
          className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-muted"
        />
        <Input
          value={keyword}
          onChange={(event) => onKeyword(event.target.value)}
          placeholder="搜商品 / 订单号 / 店铺"
          className="h-7 w-52 py-0 pl-7 text-xs"
          aria-label="搜索订单"
        />
      </div>
      <Picker
        value={year}
        onValueChange={onYear}
        label="年份"
        size="sm"
        className="h-7"
        placeholder="全部年份"
        options={[
          { value: '', label: '全部年份' },
          ...years.map((item) => ({ value: item, label: `${item} 年` })),
        ]}
      />
      <Picker
        value={biz}
        onValueChange={(value) => onBiz(value as BizScope)}
        label="业务线"
        size="sm"
        className="h-7"
        options={[
          { value: 'all', label: '全部业务' },
          { value: 'shopping', label: '只看网购' },
          { value: 'local', label: '只看外卖' },
        ]}
      />

      <Divider />

      <div className="flex flex-wrap items-center gap-1" role="group" aria-label="按状态筛选">
        {STATE_FILTER_OPTIONS.map((option) => {
          const active = states.includes(option.value);
          const count = stateCounts?.[option.value];
          return (
            <button
              key={option.value}
              type="button"
              aria-pressed={active}
              className={cn(
                'inline-flex cursor-pointer items-center gap-1.5 rounded-full px-2 py-1 text-xs font-medium leading-none ring-1 ring-inset transition-colors duration-[var(--dur-1)]',
                active
                  ? 'bg-accent-soft text-accent-strong ring-accent/25'
                  : 'text-fg2 ring-line hover:bg-hover hover:text-fg',
                !active && count === 0 && 'text-muted',
              )}
              onClick={() => toggleState(option.value)}
            >
              <span
                aria-hidden
                className="h-1.5 w-1.5 rounded-full"
                style={{ background: STATE_COLOR[option.value] }}
              />
              {option.label}
              {count !== undefined ? (
                <span className={cn('tabular-nums', active ? 'text-accent' : 'text-muted')}>
                  {count}
                </span>
              ) : null}
            </button>
          );
        })}
      </div>

      {platformOptions.length > 1 ? <Divider /> : null}

      <div className="flex flex-wrap items-center gap-1" role="group" aria-label="按平台筛选">
        {platformOptions.map((platform) => {
          const active = platforms.includes(platform.id);
          return (
            <button
              key={platform.id}
              type="button"
              aria-pressed={active}
              className={cn(
                'inline-flex cursor-pointer items-center gap-1.5 rounded-full px-2 py-1 text-xs font-medium leading-none ring-1 ring-inset transition-colors duration-[var(--dur-1)]',
                active
                  ? 'bg-accent-soft text-accent-strong ring-accent/25'
                  : 'text-fg2 ring-line hover:bg-hover hover:text-fg',
                !active && platform.orderCount === 0 && 'text-muted',
              )}
              onClick={() => togglePlatform(platform.id)}
            >
              <ShoppingBag size={11} aria-hidden className="shrink-0 text-muted" />
              {platform.name}
              <span className={cn('tabular-nums', active ? 'text-accent' : 'text-muted')}>
                {platform.orderCount}
              </span>
            </button>
          );
        })}
      </div>

      {month ? (
        <button
          type="button"
          aria-label={`清除 ${month} 月份筛选`}
          className="inline-flex cursor-pointer items-center gap-1 rounded-full bg-accent-soft px-2 py-1 text-xs font-medium leading-none text-accent-strong ring-1 ring-inset ring-accent/25 transition-colors duration-[var(--dur-1)] hover:ring-accent"
          onClick={() => onMonth('')}
        >
          {month.slice(0, 4)} 年 {Number(month.slice(5))} 月
          <span aria-hidden className="text-accent">
            ×
          </span>
        </button>
      ) : null}

      {dirty ? (
        <Button size="sm" variant="ghost" onClick={onReset} className={cn('ml-auto', FLAT_BUTTON)}>
          重置
        </Button>
      ) : null}
    </div>
  );
}
