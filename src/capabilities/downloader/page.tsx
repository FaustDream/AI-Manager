import { useEffect, useMemo, useRef, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  ChevronDown,
  Film,
  Image as ImageIcon,
  Inbox,
  Music2,
  RotateCcw,
  Trash2,
  Video,
  X,
} from 'lucide-react';

import {
  Button,
  Card,
  Field,
  Input,
  Picker,
  Section,
  SkeletonBlock,
  StateBlock,
  Tag,
  confirmAction,
  toast,
} from '@/components/ui';
import type { PickerOption } from '@/components/ui';
import { DataTable, type Column } from '@/components/ui/table';
import { errMsg, queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { listen } from '@/lib/events';

import {
  canCancel,
  canRetry,
  clampProgress,
  downloadTypeLabel,
  formatCreatedAt,
  formatDuration,
  formatLabel,
  isTerminal,
  statusView,
} from './helpers';
import type {
  DownloadType,
  DownloaderMedia,
  DownloaderProgress,
  DownloaderSettings,
  DownloaderTask,
} from './helpers';
import { Segmented } from './segmented';
import { EmptyState } from './empty-state';

const TASKS_KEY = ['downloader', 'tasks'];
const SETTINGS_KEY = ['downloader', 'settings'];
// 格式 id 可能为空，直接当 Picker 的 value 会和「自动选择」撞在一起，加个前缀隔离。
const FORMAT_PREFIX = 'fmt:';

function ProgressCell({ value, label }: { value: number; label: string }) {
  const pct = Math.round(clampProgress(value));
  return (
    <div
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={pct}
      className="flex items-center gap-2"
    >
      <div className="h-1.5 min-w-8 flex-1 overflow-hidden rounded-full bg-line">
        <div
          className="h-full rounded-full bg-accent transition-[width] duration-[var(--dur-2)]"
          style={{ width: `${pct}%` }}
        />
      </div>
      <span className="w-9 shrink-0 text-right text-xs tabular-nums text-muted">{pct}%</span>
    </div>
  );
}

export default function DownloaderPage() {
  const qc = useQueryClient();
  const { busy, run } = useBusy();

  const tasksQ = useQuery<DownloaderTask[]>({
    queryKey: TASKS_KEY,
    queryFn: () => queryCmd('downloader_tasks'),
  });
  const settingsQ = useQuery<DownloaderSettings>({
    queryKey: SETTINGS_KEY,
    queryFn: () => queryCmd('downloader_settings_get'),
  });

  const [url, setUrl] = useState('');
  const [downloadType, setDownloadType] = useState<DownloadType>('VIDEO_WITH_AUDIO');
  const [formatId, setFormatId] = useState('');
  const [media, setMedia] = useState<DownloaderMedia | null>(null);
  const [analyzeError, setAnalyzeError] = useState<string | null>(null);
  const [settingsDraft, setSettingsDraft] = useState<DownloaderSettings>({});
  const settingsInit = useRef(false);

  // 设置只在首次取回时灌入草稿；之后 refetch 不再覆盖用户正在输入的内容。
  useEffect(() => {
    if (!settingsQ.data || settingsInit.current) return;
    settingsInit.current = true;
    setSettingsDraft({
      output_dir: settingsQ.data.output_dir ?? '',
      yt_dlp_path: settingsQ.data.yt_dlp_path ?? '',
      ffmpeg_path: settingsQ.data.ffmpeg_path ?? '',
    });
  }, [settingsQ.data]);

  // SSE 只负责两件事：progress 直接改那一行让进度条跟着走，updated 让整表失效。
  // 不另建轮询——列表权威状态始终来自 downloader_tasks。
  useEffect(() => {
    let alive = true;
    const offs: (() => void)[] = [];
    void listen<DownloaderProgress>('downloader:progress', ({ payload }) => {
      if (!alive || !payload?.id) return;
      qc.setQueryData<DownloaderTask[]>(TASKS_KEY, (rows) =>
        rows?.map((row) =>
          row.id === payload.id
            ? { ...row, progress: payload.progress, status: payload.status }
            : row,
        ),
      );
    }).then((fn) => {
      if (alive) offs.push(fn);
      else fn();
    });
    void listen<unknown>('downloader:updated', () => {
      if (!alive) return;
      void qc.invalidateQueries({ queryKey: TASKS_KEY });
    }).then((fn) => {
      if (alive) offs.push(fn);
      else fn();
    });
    return () => {
      alive = false;
      offs.forEach((fn) => fn());
    };
  }, [qc]);

  const rows = tasksQ.data ?? [];
  const hasTerminal = rows.some((row) => isTerminal(row.status));

  const formatOptions: PickerOption[] = useMemo(
    () => [
      { value: '', label: '自动选择（最佳格式）' },
      ...(media?.formats ?? []).map((format) => ({
        value: `${FORMAT_PREFIX}${format.format_id}`,
        label: formatLabel(format),
      })),
    ],
    [media],
  );

  const columns: Column<DownloaderTask>[] = useMemo(
    () => [
      {
        key: 'title',
        header: '任务',
        truncate: true,
        title: (row) => row.url,
        cell: (row) => (
          <div className="min-w-0">
            <p className="truncate text-fg">{row.title || '未命名任务'}</p>
            <p className="truncate text-xs text-muted">{row.url}</p>
          </div>
        ),
      },
      {
        key: 'type',
        header: '类型',
        width: 100,
        cell: (row) => <span className="text-xs text-fg2">{downloadTypeLabel(row.download_type)}</span>,
      },
      {
        key: 'status',
        header: '状态',
        width: 92,
        cell: (row) => {
          const view = statusView(row.status);
          return <Tag tone={view.tone} dot>{view.label}</Tag>;
        },
      },
      {
        key: 'progress',
        header: '进度',
        width: 150,
        cell: (row) => <ProgressCell value={row.progress} label={`${row.title || row.url} 的下载进度`} />,
      },
      {
        key: 'created_at',
        header: '创建时间',
        width: 140,
        cell: (row) => <span className="text-xs text-muted">{formatCreatedAt(row.created_at)}</span>,
      },
      {
        key: 'error',
        header: '错误',
        width: 180,
        cell: (row) =>
          row.error ? (
            <span className="text-xs text-bad-strong">{row.error}</span>
          ) : (
            <span className="text-xs text-muted">—</span>
          ),
      },
    ],
    [],
  );

  const analyze = () =>
    void run('analyze', async () => {
      const target = url.trim();
      if (!target) {
        toast('先粘贴一个视频链接');
        return;
      }
      setAnalyzeError(null);
      setMedia(null);
      const result = await runCmd('downloader_analyze', { url: target }, {
        onError: (e) => setAnalyzeError(errMsg(e)),
      });
      if (result === undefined) return;
      setMedia(result as DownloaderMedia);
      setFormatId('');
    });

  const start = () =>
    void run('start', async () => {
      const target = url.trim();
      if (!target) {
        toast('先粘贴一个视频链接');
        return;
      }
      const result = await runCmd('downloader_start', {
        url: target,
        format_id: formatId ? formatId.slice(FORMAT_PREFIX.length) : undefined,
        download_type: downloadType,
      });
      if (result === undefined) return;
      toast('已加入下载队列');
      setUrl('');
      setMedia(null);
      setFormatId('');
      void qc.invalidateQueries({ queryKey: TASKS_KEY });
    });

  const cancelTask = (task: DownloaderTask) =>
    void run(`cancel:${task.id}`, async () => {
      if ((await runCmd('downloader_cancel', { id: task.id })) === undefined) return;
      toast('已取消下载');
      void qc.invalidateQueries({ queryKey: TASKS_KEY });
    });

  const retryTask = (task: DownloaderTask) =>
    void run(`retry:${task.id}`, async () => {
      if ((await runCmd('downloader_retry', { id: task.id })) === undefined) return;
      toast('已重新加入下载队列');
      void qc.invalidateQueries({ queryKey: TASKS_KEY });
    });

  const removeTask = (task: DownloaderTask) =>
    void run(`remove:${task.id}`, async () => {
      const ok = await confirmAction({
        title: '移除任务',
        message: `从列表移除「${task.title || task.url}」？已下载的文件不会被删除。`,
        danger: true,
        okText: '移除',
      });
      if (!ok) return;
      if ((await runCmd('downloader_remove', { id: task.id })) === undefined) return;
      toast('已移除任务');
      void qc.invalidateQueries({ queryKey: TASKS_KEY });
    });

  const clearFinished = () =>
    void run('clear', async () => {
      const ok = await confirmAction({
        title: '清空已结束任务',
        message: '清空所有已完成、失败与已取消的任务记录？已下载的文件不会被删除。',
        danger: true,
        okText: '清空',
      });
      if (!ok) return;
      if ((await runCmd('downloader_clear')) === undefined) return;
      toast('已清空任务记录');
      void qc.invalidateQueries({ queryKey: TASKS_KEY });
    });

  const setDraft = (key: keyof DownloaderSettings, value: string) =>
    setSettingsDraft((old) => ({ ...old, [key]: value }));

  const saveSettings = () =>
    void run('settings', async () => {
      if ((await runCmd('downloader_settings_set', settingsDraft)) === undefined) return;
      toast('下载设置已保存');
      settingsInit.current = false;
      void qc.invalidateQueries({ queryKey: SETTINGS_KEY });
    });

  const trail = {
    head: <span className="sr-only">操作</span>,
    width: 1,
    cell: (task: DownloaderTask) => (
      <div className="flex items-center justify-end gap-1">
        {canCancel(task.status) && (
          <Button
            variant="ghost"
            size="sm"
            aria-label={`取消 ${task.title || task.url} 的下载`}
            onClick={() => cancelTask(task)}
          >
            <X size={14} aria-hidden />
            取消
          </Button>
        )}
        {canRetry(task.status) && (
          <Button
            variant="ghost"
            size="sm"
            aria-label={`重试 ${task.title || task.url} 的下载`}
            onClick={() => retryTask(task)}
          >
            <RotateCcw size={14} aria-hidden />
            重试
          </Button>
        )}
        <Button
          variant="ghost"
          size="sm"
          aria-label={`移除任务 ${task.title || task.url}`}
          onClick={() => removeTask(task)}
        >
          <Trash2 size={14} aria-hidden />
          删除
        </Button>
      </div>
    ),
  };

  return (
    <div className="flex flex-col gap-4">
      <Section title="新建下载" note="粘贴链接解析后，选类型与格式开始下载">
        <Field
          label="视频链接"
          htmlFor="downloader-url"
          error={analyzeError}
          hint="支持 YouTube、Bilibili 等站点的视频页面链接"
        >
          <div className="flex items-center gap-2">
            <Input
              id="downloader-url"
              className="min-w-0 flex-1"
              value={url}
              onChange={(event) => setUrl(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === 'Enter') analyze();
              }}
              placeholder="https://..."
            />
            <Button variant="primary" onClick={analyze} loading={busy === 'analyze'}>
              解析
            </Button>
          </div>
        </Field>

        <div className="mt-4 flex flex-wrap items-center gap-3">
          <span className="text-xs font-medium text-fg2">下载类型</span>
          <Segmented<DownloadType>
            label="下载类型"
            value={downloadType}
            onChange={setDownloadType}
            options={[
              { value: 'VIDEO_WITH_AUDIO', label: '音画合流', icon: Video },
              { value: 'VIDEO_ONLY', label: '纯画面', icon: Film },
              { value: 'AUDIO_ONLY', label: '纯音频', icon: Music2 },
              { value: 'COVER', label: '封面', icon: ImageIcon },
            ]}
          />
        </div>

        {busy === 'analyze' ? (
          <div className="mt-4 rounded-lg border border-line bg-bg/40 p-4">
            <SkeletonBlock rows={3} />
          </div>
        ) : media ? (
          <div className="mt-4 space-y-4 rounded-lg border border-line bg-bg/40 p-4">
            <div className="flex flex-col gap-3 sm:flex-row">
              {media.thumbnail && (
                <img
                  src={media.thumbnail}
                  alt={media.title || '封面'}
                  className="h-20 w-32 shrink-0 rounded-md border border-line bg-sunken object-cover"
                />
              )}
              <div className="min-w-0 flex-1 space-y-1 text-sm">
                <p className="truncate font-medium text-fg">{media.title || '未命名视频'}</p>
                <p className="text-xs text-muted">
                  作者：{media.author || '未知'} · 时长：{formatDuration(media.duration)} · 来源：
                  {media.site || '未知'}
                </p>
                <p className="text-xs text-muted">可用格式：{media.formats.length} 个</p>
              </div>
            </div>
            <div className="flex flex-wrap items-end gap-3">
              <Field
                label="下载格式"
                htmlFor="downloader-format"
                hint="选「自动选择」则由 yt-dlp 挑最佳格式"
                className="min-w-[220px] flex-1"
              >
                <Picker
                  id="downloader-format"
                  label="下载格式"
                  value={formatId}
                  onValueChange={setFormatId}
                  options={formatOptions}
                  placeholder="自动选择（最佳格式）"
                />
              </Field>
              <Button variant="primary" onClick={start} loading={busy === 'start'}>
                开始下载
              </Button>
            </div>
          </div>
        ) : null}
      </Section>

      <Section
        title="下载任务"
        note={rows.length ? `${rows.length} 个任务` : undefined}
        flush
        actions={
          hasTerminal ? (
            <Button variant="ghost" size="sm" onClick={clearFinished} loading={busy === 'clear'}>
              <Trash2 size={14} aria-hidden />
              清空已完成
            </Button>
          ) : undefined
        }
      >
        {tasksQ.isPending ? (
          <DataTable columns={columns} rows={[]} rowKey={(row) => row.id} loading skeletonRows={4} />
        ) : tasksQ.isError ? (
          <StateBlock
            kind="error"
            title="任务列表加载失败"
            detail={errMsg(tasksQ.error)}
            onRetry={() => void tasksQ.refetch()}
          />
        ) : rows.length === 0 ? (
          <EmptyState
            icon={Inbox}
            title="还没有下载任务"
            description="在上面粘贴链接并解析，选好类型与格式后开始下载。"
            action={{
              label: '去粘贴链接',
              onClick: () => document.getElementById('downloader-url')?.focus(),
            }}
          />
        ) : (
          <DataTable columns={columns} rows={rows} rowKey={(row) => row.id} trail={trail} dense />
        )}
      </Section>

      <Card>
        <details className="group">
          <summary className="flex cursor-pointer list-none items-center gap-2 text-sm font-medium text-fg2 [&::-webkit-details-marker]:hidden">
            <ChevronDown size={14} aria-hidden className="text-muted transition-transform group-open:rotate-180" />
            下载设置
            <span className="text-xs font-normal text-muted">留空走自动探测</span>
          </summary>
          <div className="mt-4 grid gap-4 sm:grid-cols-3">
            <Field label="输出目录" htmlFor="downloader-output" hint="留空则使用默认下载目录">
              <Input
                id="downloader-output"
                value={settingsDraft.output_dir ?? ''}
                onChange={(event) => setDraft('output_dir', event.target.value)}
                placeholder="默认下载目录"
              />
            </Field>
            <Field label="yt-dlp 路径" htmlFor="downloader-ytdlp" hint="留空则自动探测已安装的 yt-dlp">
              <Input
                id="downloader-ytdlp"
                value={settingsDraft.yt_dlp_path ?? ''}
                onChange={(event) => setDraft('yt_dlp_path', event.target.value)}
                placeholder="自动探测"
              />
            </Field>
            <Field label="ffmpeg 路径" htmlFor="downloader-ffmpeg" hint="留空则自动探测系统 PATH 中的 ffmpeg">
              <Input
                id="downloader-ffmpeg"
                value={settingsDraft.ffmpeg_path ?? ''}
                onChange={(event) => setDraft('ffmpeg_path', event.target.value)}
                placeholder="自动探测"
              />
            </Field>
          </div>
          <div className="mt-4 flex justify-end">
            <Button variant="primary" onClick={saveSettings} loading={busy === 'settings'}>
              保存设置
            </Button>
          </div>
        </details>
      </Card>
    </div>
  );
}
