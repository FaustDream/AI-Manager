// 账号配置：按平台分卡片管理该平台自己的任务总闸、逐号开关与显示开关
// → 定时任务（按类型各一条，含原内置任务）→ 运行参数（签到节奏、请求超时、
// GET 重试、旅行记录条数、技能刷新间隔与 CodeBuddy 客户端目录）。
//
// 页面名保持宽泛，后续新增配置项不必再改导航；参数卡片叫「运行参数」而不是「账号配置」，
// 免得以后加东西时名字不够用。保存仍走 config_set（整份覆盖），
// 所以先取最新配置再只覆盖本页编辑的字段，不静默写回别处的改动。
// 各平台的开关改动各自即时保存，不跟着参数一起提交。
import { useEffect, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Section } from '@/components/ui/card';
import { Button } from '@/components/ui/button';
import { Input, StateBlock } from '@/components/ui/form';
import { Picker } from '@/components/ui';
import { toast } from '@/components/ui/toast';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { numOr } from '@/lib/num';
import type { AppConfig } from '@/lib/types';
import { PlatformConfigCard } from './platform-config-card';
import { ScheduleCard } from './schedule-card';

export default function AccountConfigPage() {
  const qc = useQueryClient();
  const { busy, run } = useBusy();
  // 配置是本地文件：走查询缓存，空闲预取过就直接有值，不必等一次请求再把整页留白。
  const config = useQuery<AppConfig>({
    queryKey: ['config'],
    queryFn: () => queryCmd('config_get'),
    staleTime: 60_000,
  });
  const [draft, setDraft] = useState<AppConfig | null>(config.data ?? null);
  useEffect(() => {
    if (!draft && config.data) setDraft(config.data);
  }, [config.data, draft]);

  // 下面这只是「运行参数」区：另外两张卡片不依赖 draft，先渲染出来，
  // 本地配置没到时只留一处细提示，不让整页跟着转圈。
  if (!draft) {
    return (
      <div className="flex flex-col gap-4">
        <PlatformConfigCard />
        <div id="account-task-schedule" className="scroll-mt-6">
          <ScheduleCard />
        </div>
        {config.isError ? (
          <div className="rounded-sm border border-line bg-card">
            <StateBlock
              kind="error"
              title="读取本地配置失败"
              detail="重启后端后再试；也可以点这里重试。"
              onRetry={() => void config.refetch()}
            />
          </div>
        ) : (
          <div className="rounded-sm border border-line bg-card px-4 py-3 text-xs text-muted" role="status">
            <span className="skeleton-in">正在读取本地配置…</span>
          </div>
        )}
      </div>
    );
  }
  const patch = (change: Partial<AppConfig>) => setDraft({ ...draft, ...change });

  const save = () =>
    run('config', async () => {
      // 任务开关各自即时保存；这里以最新配置为底，只覆盖本页参数字段。
      const latest = await queryCmd('config_get').catch(() => null);
      const base = latest ?? draft;
      const merged = {
        ...base,
        checkin: draft.checkin,
        network: draft.network,
        codebuddy: draft.codebuddy,
        hub: draft.hub,
        activity: { ...base.activity, travel_events_limit: draft.activity.travel_events_limit },
      };
      if ((await runCmd('config_set', { config: merged })) === undefined) return;
      toast('运行参数已保存并生效（同时写入 data/config.toml）');
      await qc.invalidateQueries({ queryKey: ['config'] });
    });

  const restore = () =>
    void config.refetch().then((result) => {
      if (result.data) setDraft(result.data);
      else toast('读取配置失败');
    });

  return (
    <div className="flex flex-col gap-4">
    <PlatformConfigCard />
    <div id="account-task-schedule" className="scroll-mt-6">
      <ScheduleCard />
    </div>
    <Section
      title={<span className="text-md">运行参数</span>}
      note="data\config.toml · 越界值保存时按允许范围修正"
      className="rounded-sm border-line-strong shadow-none"
      bodyClassName="p-4"
    >
      <div className="grid gap-x-6 gap-y-3 md:grid-cols-2">
        <label className="flex items-center gap-4 text-sm">
          <span className="w-28 shrink-0 text-muted">签到并发</span>
          <Picker
            label="签到并发"
            value={String(draft.checkin.max_concurrent)}
            onValueChange={(next) =>
              patch({ checkin: { ...draft.checkin, max_concurrent: numOr(next, 3) } })
            }
            options={[1, 2, 3, 4, 5, 6].map((n) => ({ value: String(n), label: `${n} 个` }))}
          />
        </label>
        <label className="flex items-center gap-4 text-sm">
          <span className="w-28 shrink-0 text-muted">账号间隔</span>
          <Picker
            label="账号间隔"
            value={String(draft.checkin.gap_ms)}
            onValueChange={(next) =>
              patch({ checkin: { ...draft.checkin, gap_ms: numOr(next, 0) } })
            }
            options={[0, 500, 1000, 2000, 5000].map((ms) => ({
              value: String(ms),
              label: ms === 0 ? '不间隔' : `${ms / 1000} 秒`,
            }))}
          />
        </label>
        <label className="flex items-center gap-4 text-sm">
          <span className="w-28 shrink-0 text-muted">请求超时</span>
          <Input
            type="number"
            min={3}
            max={120}
            className="w-24 tabular-nums"
            value={draft.network.timeout_secs}
            onChange={(e) =>
              patch({
                network: { ...draft.network, timeout_secs: numOr(e.target.value, 15) },
              })
            }
          />
          <span className="text-xs text-muted">秒（走代理调慢时可调大）</span>
        </label>
        <label className="flex items-center gap-4 text-sm">
          <span className="w-28 shrink-0 text-muted">GET 重试</span>
          <Picker
            label="GET 重试"
            value={String(draft.network.get_retry)}
            onValueChange={(next) =>
              patch({ network: { ...draft.network, get_retry: numOr(next, 1) } })
            }
            options={[0, 1, 2, 3].map((n) => ({ value: String(n), label: `${n} 次` }))}
          />
        </label>
        <label className="flex items-center gap-4 text-sm">
          <span className="w-28 shrink-0 text-muted">旅行记录条数</span>
          <Input
            type="number"
            min={10}
            max={500}
            className="w-24 tabular-nums"
            value={draft.activity.travel_events_limit}
            onChange={(e) =>
              patch({
                activity: {
                  ...draft.activity,
                  travel_events_limit: numOr(e.target.value, 50),
                },
              })
            }
          />
          <span className="text-xs text-muted">每账号保留（10-500）</span>
        </label>
        <label className="flex items-center gap-4 text-sm">
          <span className="w-28 shrink-0 text-muted">技能刷新</span>
          <Picker
            label="技能刷新"
            value={String(draft.hub.watch_interval_secs)}
            onValueChange={(next) =>
              patch({ hub: { ...draft.hub, watch_interval_secs: numOr(next, 3) } })
            }
            options={[0, 1, 2, 3, 5, 10, 30].map((secs) => ({
              value: String(secs),
              label: secs === 0 ? '仅启动时' : `${secs} 秒`,
            }))}
          />
          <span className="text-xs text-muted">技能 / MCP 变更检测间隔</span>
        </label>
      </div>

      {/* CodeBuddy 两个客户端的数据目录：改过安装/配置目录才需要填。 */}
      <div className="mt-4 border-t border-line pt-3">
        <div className="mb-2 text-xs font-semibold text-fg2">CodeBuddy 客户端目录（可选）</div>
        <div className="grid gap-x-6 gap-y-3 md:grid-cols-2">
          <label className="flex items-center gap-4 text-sm">
            <span className="w-28 shrink-0 text-muted">CodeBuddy IDE</span>
            <Input
              className="min-w-0 flex-1"
              value={draft.codebuddy.ide_dir}
              placeholder="%APPDATA%\CodeBuddy CN"
              onChange={(e) =>
                patch({ codebuddy: { ...draft.codebuddy, ide_dir: e.target.value } })
              }
            />
          </label>
          <label className="flex items-center gap-4 text-sm">
            <span className="w-28 shrink-0 text-muted">插件（IDEA）</span>
            <Input
              className="min-w-0 flex-1"
              value={draft.codebuddy.idea_dir}
              placeholder="%APPDATA%\JetBrains"
              onChange={(e) =>
                patch({ codebuddy: { ...draft.codebuddy, idea_dir: e.target.value } })
              }
            />
          </label>
        </div>
      </div>

      <details className="mt-4 border-t border-line pt-3 text-xs text-muted">
        <summary className="cursor-pointer font-medium text-fg2">参数说明</summary>
        <dl className="mt-3 grid gap-x-6 gap-y-2 md:grid-cols-2">
          {[
            ['签到并发', '同时跑几个账号的签到。调大更快，但同一平台短时间请求过多更容易被限流；网络差或常失败时调回 1-2。'],
            ['账号间隔', '两个账号之间等多久再发下一个。调大更稳、更不容易被限流，代价是一轮签到更慢；0 = 不等待。'],
            ['请求超时', '单次请求最多等多少秒。走代理或平台慢时调大，能少一些「超时」失败；调太小会把本来能成的请求判成失败。'],
            ['GET 重试', '只读请求（查积分/查状态）失败后再试几次。写动作不重试，避免重复提交。'],
            ['旅行记录条数', '每个账号保留多少条旅行/活动记录。只影响显示与本机存储，不影响平台数据。'],
            ['技能刷新', '技能库、各平台技能目录与 MCP 配置的变更检测间隔：别的客户端写入或手工拷贝文件后，界面最多等这么久就会自动刷新。调小更及时、更费磁盘 IO；「仅启动时」= 只在启动后同步一次，之后不再检测。'],
            ['CodeBuddy IDE', 'IDE 的数据目录（缺省 %APPDATA%\\CodeBuddy CN）；改过安装目录才需要填，留空用缺省。'],
            ['插件（IDEA）', 'JetBrains 配置目录（缺省 %APPDATA%\\JetBrains）；改过 idea.config.path 才需要填，留空用缺省。'],
          ].map(([name, desc]) => (
            <div key={name}>
              <dt className="font-medium text-fg2">{name}</dt>
              <dd className="mt-0.5 leading-relaxed">{desc}</dd>
            </div>
          ))}
        </dl>
      </details>

      <div className="mt-3 flex items-center gap-2">
        <Button
          size="sm"
          variant="primary"
          className="rounded-sm shadow-none"
          loading={busy === 'config'}
          disabled={busy === 'config'}
          onClick={save}
        >
          保存配置
        </Button>
        <Button
          size="sm"
          variant="ghost"
          className="rounded-sm shadow-none"
          disabled={busy === 'config'}
          onClick={restore}
        >
          重新读取
        </Button>
      </div>
    </Section>
    </div>
  );
}
