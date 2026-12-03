// 平台功能入口：哪个软件在账号中心显示哪些操作按钮，由这里勾。
//
// 后端注册了 14 项平台能力，其中 4 项做成自动任务（见本页上半部分），
// 这 6 项是用户可勾的「显示开关」：藏掉按钮不删凭据，也不影响自动任务执行。
// 可用性来自能力表，勾选状态来自 config.features；页面不自己声明「哪家能做什么」。
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { Switch } from '@/components/ui';
import { cn } from '@/components/ui/button';
import { toast } from '@/components/ui/toast';
import { presentationFor } from '@/capabilities/account-center/platform-presentation';
import type { FeatureMatrix } from '@/lib/types';

export function PlatformFeaturesList() {
  const qc = useQueryClient();
  const { busy, run: runBusy } = useBusy();
  const matrix = useQuery<FeatureMatrix>({
    queryKey: ['platform-features'],
    queryFn: () => queryCmd('platform_features'),
  });
  const data = matrix.data;

  const toggle = (platform: string, feature: string, next: boolean) =>
    runBusy(`feature:${platform}:${feature}`, async () => {
      // config_set 是整份覆盖：先把当前配置读回来再改这一格。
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

  const gridStyle = {
    gridTemplateColumns: `minmax(180px, 1fr) repeat(${data?.features.length ?? 0}, 104px)`,
  };
  const rowClass = 'grid items-center gap-2 px-3 py-2';

  return (
    <div className="rounded-[20px] border border-line bg-card p-4 shadow-card">
      <h2 className="pb-3 text-md font-semibold tracking-tight text-fg">平台功能</h2>
      {!data ? (
        <p className="py-8 text-center text-xs text-muted">正在读取平台能力…</p>
      ) : (
        <div className="overflow-x-auto">
          <div className="min-w-[860px]">
            <div className={cn(rowClass, 'pb-2 text-[10px] font-medium tracking-wider text-muted')} style={gridStyle}>
              <span>软件</span>
              {data.features.map((feature) => (
                <span key={feature.key}>{feature.label}</span>
              ))}
            </div>
            <div className="flex flex-col gap-1.5">
              {data.platforms.map((row) => {
                const dot = presentationFor(row.key, row.key).dot;
                return (
                  <div key={row.key} className={cn(rowClass, 'rounded-xl bg-bg')} style={gridStyle}>
                    <div className="flex min-w-0 items-center gap-2">
                      <span className={cn('h-2 w-2 shrink-0 rounded-full', dot)} aria-hidden />
                      <span className="truncate text-sm font-medium">{row.label}</span>
                    </div>
                    {data.features.map((feature, index) => {
                      const cell = row.cells[index];
                      return (
                        <div key={feature.key}>
                          <Switch
                            checked={cell.enabled}
                            disabled={!cell.available || !!busy}
                            label={`${row.label}：${feature.label}`}
                            hint={cell.available ? feature.hint : cell.note || '这个平台没有这项能力'}
                            size="sm"
                            onCheckedChange={(next) => toggle(row.key, feature.key, next)}
                          />
                        </div>
                      );
                    })}
                  </div>
                );
              })}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
