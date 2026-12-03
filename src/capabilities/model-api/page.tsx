// 接口反代：把豆包账号暴露成本机 OpenAI / Anthropic / Responses 兼容接口。
//
// 从 设置 → 常规 迁出后的一级标签页。这里只做「服务」该做的事：
// 状态与启停、地址/端口/Key、运行统计与最近调用、客户端接入示例、模型目录、自检。
// 端口/Key/模型的读写仍走命令面（model_api_*），页面不直接 invoke。
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useMemo, useState } from 'react';
import { Hint, Notice, Tag, Tooltip } from '@/components/ui';
import { Button, cn } from '@/components/ui/button';
import { Section } from '@/components/ui/card';
import { confirmAction } from '@/components/ui/confirm';
import { Input, SkeletonBlock, StateBlock } from '@/components/ui/form';
import { DataTable, type Column } from '@/components/ui/table';
import { toast } from '@/components/ui/toast';
import { queryCmd, runCmd } from '@/lib/cmd';
import { fmtMs, fmtTime } from '@/lib/format';
import { errText } from '@/lib/ipc';
import { navigate } from '@/lib/nav';
import type { CallRecord, ModelApiInfo, ModelApiProbe, ModelApiStats, ModelEntry } from '@/lib/types';

/** 运行时长：超过一天只说天/小时，秒级只在刚启动时有意义。 */
function fmtUptime(secs: number): string {
  if (!secs) return '—';
  if (secs < 60) return `${secs} 秒`;
  if (secs < 3600) return `${Math.floor(secs / 60)} 分`;
  if (secs < 86400) return `${Math.floor(secs / 3600)} 小时 ${Math.floor((secs % 3600) / 60)} 分`;
  return `${Math.floor(secs / 86400)} 天 ${Math.floor((secs % 86400) / 3600)} 小时`;
}

/** 调用路径 → 人话。统计表里只留接口名，排障时不用再对照文档。 */
const ENDPOINT_LABEL: Record<string, string> = {
  '/v1/chat/completions': 'OpenAI Chat',
  '/v1/messages': 'Anthropic Messages',
  '/v1/messages/count_tokens': 'Token 估算',
  '/v1/responses': 'OpenAI Responses',
  '/responses': 'OpenAI Responses',
  '/v1/models': '模型目录',
};

/** 调用记录没有主键：ts + path + 原顺序拼成行 key，同一毫秒的并发请求也不会撞。 */
type CallRow = { call: CallRecord; key: string };

const callColumns: Column<CallRow>[] = [
  {
    key: 'ts',
    header: '时间',
    width: 128,
    className: 'tabular-nums text-muted',
    cell: (row) => fmtTime(row.call.ts),
  },
  {
    key: 'endpoint',
    header: '接口',
    truncate: true,
    title: (row) => row.call.path,
    cell: (row) => (
      <>
        <span className="text-fg">{ENDPOINT_LABEL[row.call.path] ?? row.call.path}</span>
        <span className="ml-2 font-mono text-xs text-muted">{row.call.path}</span>
      </>
    ),
  },
  {
    key: 'status',
    header: '状态',
    width: 80,
    cell: (row) => (
      <span className={cn('tabular-nums', row.call.ok ? 'text-ok' : 'text-bad')}>
        {row.call.status || '—'}
      </span>
    ),
  },
  {
    key: 'ms',
    header: '耗时',
    width: 80,
    align: 'right',
    className: 'text-muted',
    cell: (row) => fmtMs(row.call.ms),
  },
];

export default function ModelApiPage() {
  const qc = useQueryClient();
  const infoQ = useQuery<ModelApiInfo>({
    queryKey: ['model-api-info'],
    queryFn: () => queryCmd('model_api_info'),
    retry: false,
    refetchInterval: 15_000,
  });
  const statsQ = useQuery<ModelApiStats>({
    queryKey: ['model-api-stats'],
    queryFn: () => queryCmd('model_api_stats'),
    retry: false,
    refetchInterval: (query) => (query.state.error ? false : 5_000),
  });
  const info = infoQ.data ?? null;
  const stats = statsQ.data ?? null;

  const [portDraft, setPortDraft] = useState<string | null>(null);
  const [savingPort, setSavingPort] = useState(false);
  const [toggling, setToggling] = useState(false);
  const [restarting, setRestarting] = useState(false);
  const [probing, setProbing] = useState(false);
  const [probe, setProbe] = useState<ModelApiProbe | null>(null);
  const [copied, setCopied] = useState('');
  const [models, setModels] = useState<ModelEntry[] | null>(null);
  const [loadingModels, setLoadingModels] = useState(false);
  const [modelFilter, setModelFilter] = useState('');
  const [snippetKey, setSnippetKey] = useState<'openai' | 'anthropic' | 'responses' | 'claude-code'>(
    'openai',
  );

  const refresh = () => {
    void qc.invalidateQueries({ queryKey: ['model-api-info'] });
    void qc.invalidateQueries({ queryKey: ['model-api-stats'] });
  };

  const copy = async (text: string, tag: string) => {
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      setCopied(tag);
      window.setTimeout(() => setCopied((current) => (current === tag ? '' : current)), 1600);
    } catch {
      toast('复制失败，请手动选中复制');
    }
  };

  const toggleRun = async () => {
    if (!info) return;
    setToggling(true);
    const next = await runCmd(info.running ? 'model_api_stop' : 'model_api_start');
    setToggling(false);
    if (!next) return;
    qc.setQueryData(['model-api-info'], next);
    setPortDraft(null);
    refresh();
    if (!next.running) {
      toast('已停止监听，正在接入的客户端会连不上');
    } else if (next.port !== next.configured_port) {
      toast(`端口 ${next.configured_port} 被占用，已改用 ${next.port}`);
    } else {
      toast(`已启动：http://127.0.0.1:${next.port}/v1`);
    }
  };

  const restart = async () => {
    setRestarting(true);
    const next = await runCmd('model_api_restart');
    setRestarting(false);
    if (!next) return;
    qc.setQueryData(['model-api-info'], next);
    refresh();
    toast(
      next.port === next.configured_port
        ? `已重启：http://127.0.0.1:${next.port}/v1`
        : `已重启；配置端口 ${next.configured_port} 被占用，实际监听 ${next.port}`,
    );
  };

  const regenerate = async () => {
    const ok = await confirmAction({
      title: '重新生成 API Key？',
      message: '旧 Key 会立即作废，正在用它接入的客户端需要改用新 Key。',
    });
    if (!ok) return;
    const next = await runCmd('model_api_regenerate_key');
    if (!next) return;
    qc.setQueryData(['model-api-info'], next);
    toast('已生成新的 API Key，旧 Key 已作废');
  };

  const savePort = async () => {
    if (!info) return;
    const port = Number.parseInt((portDraft ?? '').trim(), 10);
    if (!Number.isInteger(port) || port < 1024 || port > 65535) {
      toast('端口需在 1024–65535 之间');
      return;
    }
    if (port === info.configured_port) {
      setPortDraft(null);
      return;
    }
    setSavingPort(true);
    const next = await runCmd('model_api_set_port', { port });
    setSavingPort(false);
    if (!next) return;
    qc.setQueryData(['model-api-info'], next);
    setPortDraft(null);
    refresh();
    toast(
      next.port === next.configured_port
        ? `端口已改为 ${next.port}`
        : `端口 ${next.configured_port} 被占用，已改用 ${next.port}`,
    );
  };

  const probeRun = async () => {
    setProbing(true);
    const result = await runCmd('model_api_probe');
    setProbing(false);
    if (!result) return;
    setProbe(result);
    toast(
      result.ok
        ? `自检通过：HTTP ${result.status}，${fmtMs(result.ms)}`
        : `自检未通过：${result.detail}`,
    );
  };

  const loadModels = async () => {
    setLoadingModels(true);
    const list = await runCmd('model_api_models');
    setLoadingModels(false);
    setModels(list ?? []);
  };

  const shownPort = info ? (info.running ? info.port : info.configured_port) : 0;
  const fellBack = !!info && info.running && info.port !== info.configured_port;
  const base = info ? `http://127.0.0.1:${shownPort}` : '';
  const key = info?.key ?? '';
  const portValue = portDraft ?? String(info?.configured_port ?? '');

  const visibleModels = useMemo(() => {
    const text = modelFilter.trim().toLowerCase();
    const list = models ?? [];
    return text
      ? list.filter(
          (model) => model.id.toLowerCase().includes(text) || model.name.toLowerCase().includes(text),
        )
      : list;
  }, [models, modelFilter]);

  const snippets = useMemo(() => {
    const b = base || 'http://127.0.0.1:<端口>';
    const k = key || '<API Key>';
    return {
      openai: `import OpenAI from "openai";

const client = new OpenAI({
  baseURL: "${b}/v1",
  apiKey: "${k}",
});

const reply = await client.chat.completions.create({
  model: "<模型 ID>",
  messages: [{ role: "user", content: "你好" }],
});
console.log(reply.choices[0]?.message?.content);`,
      anthropic: `import Anthropic from "@anthropic-ai/sdk";

const client = new Anthropic({
  baseURL: "${b}",            // Anthropic SDK 自己拼 /v1/messages
  apiKey: "${k}",             // 也认 x-api-key 头
});

const msg = await client.messages.create({
  model: "<模型 ID>",
  max_tokens: 1024,
  messages: [{ role: "user", content: "你好" }],
});`,
      responses: `import OpenAI from "openai";

const client = new OpenAI({
  baseURL: "${b}/v1",
  apiKey: "${k}",
});

const res = await client.responses.create({
  model: "<模型 ID>",
  input: "你好",
});
console.log(res.output_text);`,
      'claude-code': `# Claude Code 走环境变量，不需要改代码
ANTHROPIC_BASE_URL=${b}
ANTHROPIC_AUTH_TOKEN=${k}
ANTHROPIC_MODEL=<模型 ID>`,
    } satisfies Record<typeof snippetKey, string>;
  }, [base, key]);

  const snippetTabs: { key: typeof snippetKey; label: string; endpoint: string }[] = [
    { key: 'openai', label: 'OpenAI SDK', endpoint: 'POST /v1/chat/completions' },
    { key: 'anthropic', label: 'Anthropic SDK', endpoint: 'POST /v1/messages' },
    { key: 'responses', label: 'Responses SDK', endpoint: 'POST /v1/responses' },
    { key: 'claude-code', label: 'Claude Code', endpoint: '环境变量' },
  ];

  return (
    <div className="stagger flex flex-col gap-5">
      <Section
        title="豆包接口反代"
        className="rounded-[20px]"
        bodyClassName="p-4 sm:p-5"
        note={
          <span className="flex flex-wrap items-center gap-2">
            {info && (
              <Tag tone={info.running ? 'ok' : 'muted'} dot className="rounded-full px-2.5 py-0.5">
                {info.running ? '运行中' : '已停止'}
              </Tag>
            )}
            <span>仅本机访问</span>
          </span>
        }
        actions={
          info && (
            <>
              <Button
                variant={info.running ? 'default' : 'primary'}
                onClick={() => void toggleRun()}
                loading={toggling}
              >
                {info.running ? '停止' : '启动'}
              </Button>
              <Hint content="停掉旧监听后按配置端口重新绑定" focusable={false}>
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => void restart()}
                  loading={restarting}
                  disabled={!info.running}
                >
                  重启
                </Button>
              </Hint>
              <Hint content="带 Key 真发一次 /v1/models，验证监听、鉴权与上游" focusable={false}>
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => void probeRun()}
                  loading={probing}
                  disabled={!info.running}
                >
                  自检
                </Button>
              </Hint>
            </>
          )
        }
      >
        <div className="flex flex-wrap items-center gap-2 text-xs text-muted">
          <span>兼容接口</span>
          {['OpenAI Chat', 'Anthropic Messages', 'OpenAI Responses'].map((name) => (
            <span key={name} className="rounded-full border border-line bg-bg/60 px-2 py-0.5 font-mono text-fg2">
              {name}
            </span>
          ))}
        </div>

        {infoQ.isLoading && <SkeletonBlock rows={4} className="mt-3" />}
        {infoQ.isError && (
          <StateBlock
            kind="error"
            title="读取接口状态失败"
            detail={errText(infoQ.error)}
            onRetry={() => infoQ.refetch()}
          />
        )}

        {info && (
          <>
            <div className="mt-4 grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
              <Metric label="运行时长" value={stats ? fmtUptime(stats.uptime_secs) : '—'} />
              <Metric label="累计请求" value={stats ? String(stats.requests) : '—'} />
              <Metric
                label="失败"
                value={stats ? String(stats.failures) : '—'}
                tone={stats && stats.failures > 0 ? 'bad' : undefined}
              />
              <Metric label="平均耗时" value={stats && stats.requests ? fmtMs(stats.avg_ms) : '—'} />
            </div>

            {/* 连接信息按字段分组：地址 / 端口 / Key 各自成块，避免一长排标签小字 */}
            <div className="mt-4 grid gap-3 border-t border-line pt-4 sm:grid-cols-2">
              <div className="flex flex-col gap-2">
                <span className="text-xs text-muted">接口地址</span>
                <div className="flex flex-wrap items-center gap-2">
                  <code className="min-w-0 flex-1 truncate rounded-full border border-line bg-card px-3 py-1.5 text-xs select-all">{base}/v1</code>
                  <Button size="sm" variant="ghost" onClick={() => void copy(`${base}/v1`, 'base')}>
                    {copied === 'base' ? '已复制' : '复制地址'}
                  </Button>
                </div>
                {!info.running && <span className="text-xs text-muted">未启动，客户端暂时连不上</span>}
              </div>

              <div className="flex flex-col gap-2">
                <span className="text-xs text-muted">监听端口</span>
                <div className="flex flex-wrap items-center gap-2">
                  <Input
                    className="h-8 w-24 rounded-full px-3"
                    value={portValue}
                    onChange={(e) => setPortDraft(e.target.value)}
                    placeholder="43861"
                    inputMode="numeric"
                  />
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => void savePort()}
                    loading={savingPort}
                    disabled={portDraft === null || portDraft.trim() === String(info.configured_port)}
                  >
                    保存
                  </Button>
                  <span className="text-xs text-muted">{info.running ? '改完立即重启' : '启动时生效'}</span>
                </div>
              </div>

              <div className="flex flex-col gap-2 sm:col-span-2">
                <span className="text-xs text-muted">API Key</span>
                <div className="flex flex-wrap items-center gap-2">
                  <code className="min-w-0 flex-1 truncate rounded-full border border-line bg-card px-3 py-1.5 text-xs select-all">
                    {info.key}
                  </code>
                  <Button size="sm" variant="ghost" onClick={() => void copy(info.key, 'key')}>
                    {copied === 'key' ? '已复制' : '复制 Key'}
                  </Button>
                  <Button size="sm" variant="ghost" onClick={() => void regenerate()}>
                    重新生成
                  </Button>
                </div>
              </div>
            </div>

            {fellBack && (
              <Notice tone="warn" className="mt-3 rounded-2xl px-4 py-2.5 text-xs">
                配置端口 {info.configured_port} 被占用，已自动改用 {info.port}。客户端请按上面的地址填写。
              </Notice>
            )}

            {probe && (
              <div className="mt-4">
                <Notice tone={probe.ok ? 'info' : 'bad'} className="rounded-2xl px-4 py-3">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className={probe.ok ? 'text-ok' : 'text-bad'}>
                      自检{probe.ok ? '通过' : '未通过'}
                    </span>
                    <span className="text-xs text-muted">
                      HTTP {probe.status || '—'} · {fmtMs(probe.ms)} · {probe.url}
                    </span>
                  </div>
                  <div className="mt-1 text-xs leading-relaxed text-fg2">{probe.detail}</div>
                </Notice>
              </div>
            )}

            {stats && (
              <p className="mt-3 text-xs text-muted">
                本次监听启动于 {fmtTime(stats.started_at)}，最近一次调用{' '}
                {fmtTime(stats.last_request_at)}。停止后保留上一次监听的统计，重启归零。
              </p>
            )}
          </>
        )}
      </Section>

      {info && (
        <div className="grid items-start gap-4 lg:grid-cols-[minmax(0,1.15fr)_minmax(0,.85fr)]">
          <Section
            title="接入方式"
            className="rounded-[20px]"
            bodyClassName="p-4 sm:p-5"
            note="地址 + Key + 模型 ID"
            actions={
              <Button
                size="sm"
                variant="soft"
                onClick={() => void copy(snippets[snippetKey], 'snippet')}
              >
                {copied === 'snippet' ? '已复制' : '复制示例'}
              </Button>
            }
          >
            {/* 示例切换用胶囊分段：选中白底小阴影，和整页的分段控件保持一套语言 */}
            <div className="flex w-fit flex-wrap gap-1 rounded-full border border-line bg-bg/60 p-1">
              {snippetTabs.map((tab) => (
                <Tooltip key={tab.key} content={tab.endpoint}>
                  <button
                    type="button"
                    onClick={() => setSnippetKey(tab.key)}
                    className={cn(
                      'h-8 cursor-pointer rounded-full px-3 text-xs font-medium transition-colors duration-[var(--dur-1)]',
                      snippetKey === tab.key
                        ? 'bg-card text-fg shadow-card'
                        : 'text-muted hover:bg-hover/60 hover:text-fg',
                    )}
                  >
                    {tab.label}
                  </button>
                </Tooltip>
              ))}
            </div>
            <div className="mt-3 font-mono text-xs text-muted">
              {snippetTabs.find((tab) => tab.key === snippetKey)?.endpoint}
            </div>
            <pre className="mt-2 max-h-[22rem] overflow-auto whitespace-pre-wrap break-words rounded-2xl border border-line bg-bg/60 p-4 font-mono text-xs leading-relaxed text-fg2 select-all">
              {snippets[snippetKey]}
            </pre>
          </Section>

          <Section
            title="可用模型"
            className="rounded-[20px]"
            bodyClassName="p-4 sm:p-5"
            note={models ? `共 ${models.length} 个` : '所有启用豆包账号的并集'}
            actions={
              <Button
                size="sm"
                variant="soft"
                onClick={() => void loadModels()}
                loading={loadingModels}
              >
                {models ? '刷新' : '获取模型'}
              </Button>
            }
          >
            {models ? (
              <>
                <Input
                  className="w-full rounded-full px-3"
                  placeholder="搜索模型名称或 ID"
                  value={modelFilter}
                  onChange={(e) => setModelFilter(e.target.value)}
                />
                {visibleModels.length === 0 ? (
                  <StateBlock
                    kind="empty"
                    title="没有匹配的模型"
                    detail="换个关键词，或点右上角重新获取模型目录。"
                  />
                ) : (
                  <div className="mt-3 flex max-h-[19rem] flex-col gap-1 overflow-y-auto rounded-2xl border border-line bg-bg/60 p-2">
                    {visibleModels.map((model) => (
                      <Tooltip key={model.id} content="点击复制模型 ID">
                        <button
                          type="button"
                          onClick={() => void copy(model.id, `model:${model.id}`)}
                          className="flex cursor-pointer items-baseline gap-2 rounded-xl px-3 py-2 text-left transition-colors duration-[var(--dur-1)] hover:bg-hover/60"
                        >
                          <span className="shrink-0 text-md text-fg2">{model.name}</span>
                          <code className="min-w-0 flex-1 truncate text-xs text-muted">{model.id}</code>
                          <span className="shrink-0 text-xs text-muted">
                            {copied === `model:${model.id}` ? '已复制' : ''}
                          </span>
                        </button>
                      </Tooltip>
                    ))}
                  </div>
                )}
              </>
            ) : (
              <StateBlock
                kind="empty"
                title="还没有拉取模型"
                detail="点「获取模型」用账号凭据拉目录；接口停着也能查。"
              />
            )}
          </Section>
        </div>
      )}

      <Section
        title="最近调用"
        className="rounded-[20px]"
        flush
        note={stats ? `最近 ${stats.recent.length} 次 · 5 秒自动刷新` : '读取统计中…'}
        actions={
          <Button size="sm" variant="ghost" onClick={() => navigate('logs', { module: 'model_api' })}>
            查看接口日志
          </Button>
        }
      >
        {statsQ.isError ? (
          <StateBlock
            kind="error"
            title="读取运行统计失败"
            detail={errText(statsQ.error)}
            onRetry={() => statsQ.refetch()}
          />
        ) : !stats || stats.recent.length === 0 ? (
          <StateBlock
            kind="empty"
            title={info?.running ? '还没有客户端调用' : '接口未运行'}
            detail={
              info?.running
                ? '把上面的地址和 Key 填进客户端，第一次请求就会出现在这里。'
                : '启动后这里会记录每一次调用。'
            }
          />
        ) : (
          <DataTable
            columns={callColumns}
            rows={stats.recent.map((call, index) => ({
              call,
              key: `${call.ts}-${call.path}-${index}`,
            }))}
            rowKey={(row) => row.key}
            dense
            className="text-md [&_th]:py-2 [&_td]:py-2"
          />
        )}
      </Section>

      {/* 排障提示默认收起：常用路径已在页面里，长说明不再占据第一屏 */}
      <details className="rounded-[20px] border border-line bg-bg/50 px-4 py-3 text-xs text-muted">
        <summary className="cursor-pointer font-medium text-fg2">安全与排障提示</summary>
        <div className="mt-2 leading-relaxed">
          接口只监听 127.0.0.1，局域网与公网不能访问。Key 泄露后请立刻重新生成；客户端连接失败时先点「自检」，
          再到日志页按模块 <span className="font-mono">model_api</span> 查看请求转发、换号与上游报错。
        </div>
      </details>
    </div>
  );
}

function Metric({
  label,
  value,
  tone,
}: {
  label: string;
  value: string;
  tone?: 'bad';
}) {
  return (
    <div className="rounded-2xl border border-line bg-bg/60 px-3 py-3">
      <div className="text-xs text-muted">{label}</div>
      <div className={cn('mt-1 text-xl font-semibold tabular-nums text-fg', tone === 'bad' && 'text-bad')}>
        {value}
      </div>
    </div>
  );
}
