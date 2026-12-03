// 平台能力矩阵的前端入口：和「显示开关」分开，专门回答「这家平台到底有没有这项能力」。
//
// 与 features.on 的区别：能力列查不到时按不支持处理，避免界面给一个注定失败的动作；
// 只有矩阵还没取回来的首屏才按可用处理，防止按钮闪掉。
import { useCallback } from 'react';
import { useQuery } from '@tanstack/react-query';
import { queryCmd } from './cmd';
import type { CapabilityMatrix } from './types';

export type CapabilityCheck = (platform: string, feature: string) => boolean;

export function resolveCapability(
  matrix: CapabilityMatrix | undefined,
  platform: string,
  feature: string,
): boolean {
  if (!matrix) return true;
  const row = matrix.platforms.find((item) => item.key === platform);
  const index = matrix.features.findIndex((item) => item.key === feature);
  if (!row || index < 0) return false;
  return row.cells[index]?.state !== 'none';
}

export function usePlatformCapabilities(): {
  data?: CapabilityMatrix;
  available: CapabilityCheck;
} {
  const { data } = useQuery<CapabilityMatrix>({
    queryKey: ['platform-capabilities'],
    queryFn: () => queryCmd('platform_capabilities'),
    staleTime: 30_000,
  });
  const available = useCallback<CapabilityCheck>(
    (platform, feature) => resolveCapability(data, platform, feature),
    [data],
  );
  return { data, available };
}
