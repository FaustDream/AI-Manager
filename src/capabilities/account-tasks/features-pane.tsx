// 各平台可用功能表：从设置页搬到这里，与账号级任务开关同处一屏。
// 两层判据仍由后端给：可用性来自能力表，勾选状态来自 config.features；
// 页面只负责渲染与即时保存，不自己声明「哪家能做什么」。
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { Section } from '@/components/ui/card';
import { DataTable, type Column } from '@/components/ui/table';
import { Hint, Switch } from '@/components/ui';
import { toast } from '@/components/ui/toast';
import type { FeatureMatrix, FeatureRow } from '@/lib/types';

export function PlatformFeaturesPane() {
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

  const columns: Column<FeatureRow>[] = data
    ? [
        {
          key: 'platform',
          header: '软件',
          width: 180,
          cell: (row) => <span className="whitespace-nowrap font-medium">{row.label}</span>,
        },
        ...data.features.map((feature, index) => ({
          key: feature.key,
          header: (
            <Hint focusable={false} content={feature.hint}>
              {feature.label}
            </Hint>
          ),
          width: 116,
          cell: (row: FeatureRow) => {
            const cell = row.cells[index];
            if (!cell.available) {
              return (
                <Hint focusable={false} className="cursor-help text-xs text-muted" content={cell.note}>
                  平台不支持
                </Hint>
              );
            }
            return (
              <Switch
                checked={cell.enabled}
                disabled={!!busy}
                label={`${row.label}：${feature.label}`}
                hint={feature.hint}
                size="sm"
                onCheckedChange={(next) => toggle(row.key, feature.key, next)}
              />
            );
          },
        })),
      ]
    : [];

  return (
    <Section
      title={
        <Hint
          focusable={false}
          content="控制账号中心显示哪些入口；取消勾选不会删除凭据，也不影响已排好的定时任务。平台不支持的格子只给原因，不给勾。"
        >
          各平台功能
        </Hint>
      }
    >
      {!data ? (
        <p className="py-6 text-center text-xs text-muted">正在读取平台能力…</p>
      ) : (
        <div className="overflow-x-auto">
          <DataTable dense columns={columns} rows={data.platforms} rowKey={(row) => row.key} empty={null} />
        </div>
      )}
    </Section>
  );
}
