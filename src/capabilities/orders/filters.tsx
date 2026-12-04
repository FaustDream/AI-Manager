// 订单筛选条：关键词 / 年份 / 业务线 / 归一状态 / 平台。
//
// 只表达筛选条件，不发请求；筛选后的统计与表格由页面算。

import { Input, Picker, cn } from '@/components/ui';
import type { OrderState, PlatformInfo } from '@/lib/types';
import { STATE_FILTER_OPTIONS } from './stats';
import type { BizScope } from './overview-model';

export function OrderFilters({
  keyword,
  onKeyword,
  year,
  onYear,
  years,
  states,
  onStates,
  biz,
  onBiz,
  platforms,
  onPlatforms,
  platformOptions,
}: {
  keyword: string;
  onKeyword: (value: string) => void;
  year: string;
  onYear: (value: string) => void;
  years: string[];
  states: OrderState[];
  onStates: (value: OrderState[]) => void;
  biz: BizScope;
  onBiz: (value: BizScope) => void;
  platforms: string[];
  onPlatforms: (value: string[]) => void;
  platformOptions: PlatformInfo[];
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

  return (
    <div className="flex flex-wrap items-center gap-2">
      <Input
        value={keyword}
        onChange={(event) => onKeyword(event.target.value)}
        placeholder="搜商品 / 订单号 / 店铺"
        className="w-52"
        aria-label="搜索订单"
      />
      <Picker
        value={year}
        onValueChange={onYear}
        label="年份"
        size="sm"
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
        options={[
          { value: 'all', label: '全部业务' },
          { value: 'shopping', label: '只看网购' },
          { value: 'local', label: '只看外卖' },
        ]}
      />
      <div className="flex flex-wrap items-center gap-1" role="group" aria-label="按状态筛选">
        {STATE_FILTER_OPTIONS.map((option) => {
          const active = states.includes(option.value);
          return (
            <button
              key={option.value}
              type="button"
              aria-pressed={active}
              className={cn(
                'cursor-pointer rounded-full border px-2.5 py-1 text-xs transition-colors',
                active
                  ? 'border-accent/40 bg-accent-soft text-accent-strong'
                  : 'border-line text-fg2 hover:bg-hover',
              )}
              onClick={() => toggleState(option.value)}
            >
              {option.label}
            </button>
          );
        })}
      </div>
      <div className="flex flex-wrap items-center gap-1" role="group" aria-label="按平台筛选">
        {platformOptions.map((platform) => {
          const active = platforms.includes(platform.id);
          return (
            <button
              key={platform.id}
              type="button"
              aria-pressed={active}
              className={cn(
                'cursor-pointer rounded-full border px-2.5 py-1 text-xs transition-colors',
                active
                  ? 'border-accent/40 bg-accent-soft text-accent-strong'
                  : 'border-line text-fg2 hover:bg-hover',
              )}
              onClick={() => togglePlatform(platform.id)}
            >
              {platform.name}
            </button>
          );
        })}
      </div>
    </div>
  );
}
