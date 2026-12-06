// ZCode 运行现状的前端状态：初值取自命令，之后由 SSE `zcode:state` 推送覆盖。
// 权威数据在后端，这里不轮询——客户端何时启动、登录何时变化只有后端知道。
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useEffect } from 'react';
import { queryCmd } from '@/lib/cmd';
import { listen } from '@/lib/events';
import type { ZcodeState } from '@/lib/types';

export const ZCODE_STATE_KEY = ['zcode-state'] as const;

/**
 * 「活动」面板按账号查可领套餐的查询键。「刷新资格」的结果写进同一组键，
 * 卡片上的「可领」标记也从这里读——两处同源，不会各说各的。
 */
export const zcodePlansKey = (iid: string) => ['zcode-claim-plans', iid] as const;

export function useZcodeState() {
  const qc = useQueryClient();
  const query = useQuery<ZcodeState>({
    queryKey: ZCODE_STATE_KEY,
    queryFn: () => queryCmd('zcode_state'),
    // 变化由事件推过来，不随窗口聚焦重取。新鲜期保持默认：卸载期间收不到推送，
    // 所以每次挂载都要重读一次（先出缓存值，再被新值替换）
    refetchOnWindowFocus: false,
  });

  useEffect(() => {
    let alive = true;
    const un = listen<ZcodeState>('zcode:state', (e) => {
      if (!alive) return;
      const next = e.payload;
      if (!next || typeof next !== 'object') return;
      qc.setQueryData(ZCODE_STATE_KEY, next);
    });
    return () => {
      alive = false;
      void un.then((fn) => fn()).catch(() => {});
    };
  }, [qc]);

  return {
    state: query.data,
    isLoading: query.isLoading,
    error: query.error,
    /** 重读一次（读取失败后的「重试」用） */
    refresh: () => void query.refetch(),
    /** 命令直接返回了新状态时（如关闭 ZCode）写回缓存，界面不必等下一次推送 */
    apply: (next: ZcodeState) => qc.setQueryData(ZCODE_STATE_KEY, next),
  };
}
