// 功能开关：按软件列出它自己支持的功能，有什么就开什么。
//
// 不用统一矩阵：平台不支持的功能连开关都不画，避免每个平台都挂一排永远点不动的按钮。
// 可用性来自能力表，勾选来自 config.features；这里只显示开关，不改平台能力、不停定时任务。
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { Switch } from '@/components/ui';
import { cn } from '@/components/ui/button';
import { toast } from '@/components/ui/toast';
import { presentationFor } from '@/capabilities/account-center/platform-presentation';
import type { FeatureMatrix } from '@/lib/types';

export function PlatformFeatures() {
  const qc = useQueryClient();
  const { busy, run: runBusy } = useBusy();
  const matrix = useQuery<FeatureMatrix>({
    queryKey: ['platform-features'],
    queryFn: () => queryCmd('platform_features'),
  });
  const data = matrix.data;

  const toggle = (platform: string, feature: string, next: boolean) =>
    runBusy(`feature:${platform}:${feature}`, async () => {
      // config_set 是整份覆盖：先读回当前配置，只改这一格。
      const cfg = await queryCmd('config_get').catch(() => null);
      if (!cfg) {
        toast('读不到当前配置，稍后再试一次');
        return;
      }
      const current = cfg.features ?? {};
      const saved = await runCmd('config_set', {
        config: {
          ...cfg,
          features: {
            ...current,
            [platform]: { ...(current[platform] ?? {}), [feature]: next },
          },
        },
      });
      if (saved === undefined) return;
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['platform-features'] }),
        qc.invalidateQueries({ queryKey: ['config'] }),
      ]);
    });

  return (
    <div className="rounded-[20px] border border-line bg-card p-4 shadow-card">
      <h2 className="pb-3 text-md font-semibold tracking-tight text-fg">功能开关</h2>
      {!data ? (
        <p className="py-8 text-center text-xs text-muted">正在读取平台能力…</p>
      ) : (
        <div className="flex flex-col gap-2">
          {data.platforms.map((row) => {
            const usable = data.features
              .map((feature, index) => ({ feature, cell: row.cells[index] }))
              .filter(({ cell }) => cell?.available);
            const dot = presentationFor(row.key, row.key).dot;
            return (
              <div key={row.key} className="flex flex-wrap items-center gap-x-4 gap-y-2 rounded-xl bg-bg px-3 py-2.5">
                <div className="flex min-w-[150px] items-center gap-2">
                  <span className={cn('h-2 w-2 shrink-0 rounded-full', dot)} aria-hidden />
                  <span className="text-sm font-medium text-fg">{row.label}</span>
                  <span className="shrink-0 text-[10px] tabular-nums text-muted">{usable.length} 项</span>
                </div>
                {usable.length === 0 ? (
                  <span className="text-xs text-muted">暂无可配置功能</span>
                ) : (
                  <div className="flex flex-wrap items-center gap-2">
                    {usable.map(({ feature, cell }) => (
                      <div
                        key={feature.key}
                        className="flex items-center gap-2 rounded-full border border-line bg-card px-2.5 py-1"
                      >
                        <span className="text-xs text-fg2">{feature.label}</span>
                        <Switch
                          checked={cell.enabled}
                          disabled={!!busy}
                          label={`${row.label}：${feature.label}`}
                          hint={feature.hint}
                          size="sm"
                          onCheckedChange={(next) => toggle(row.key, feature.key, next)}
                        />
                      </div>
                    ))}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
