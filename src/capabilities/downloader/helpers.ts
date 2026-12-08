// 下载页与后端命令之间的契约镜像：命令还没落进 cmd.ts 时页面照样能写，
// 落盘后与 backend 的类型对账即可——这一层只放类型和纯展示映射，不碰传输。

export type DownloadType = 'VIDEO_WITH_AUDIO' | 'VIDEO_ONLY' | 'AUDIO_ONLY' | 'COVER';

export interface DownloaderFormat {
  format_id: string;
  resolution_label?: string;
  ext?: string;
  note?: string;
}

export interface DownloaderMedia {
  title: string;
  author?: string;
  /** 秒 */
  duration?: number;
  thumbnail?: string;
  site?: string;
  formats: DownloaderFormat[];
}

export interface DownloaderTask {
  id: string;
  url: string;
  title?: string;
  status: string;
  /** 0–100 */
  progress: number;
  download_type: DownloadType;
  created_at: string;
  error?: string;
}

export interface DownloaderSettings {
  output_dir?: string;
  yt_dlp_path?: string;
  ffmpeg_path?: string;
}

export interface DownloaderProgress {
  id: string;
  progress: number;
  status: string;
}

export const DOWNLOAD_TYPES: { value: DownloadType; label: string }[] = [
  { value: 'VIDEO_WITH_AUDIO', label: '音画合流' },
  { value: 'VIDEO_ONLY', label: '纯画面' },
  { value: 'AUDIO_ONLY', label: '纯音频' },
  { value: 'COVER', label: '封面' },
];

export function downloadTypeLabel(type: string): string {
  return DOWNLOAD_TYPES.find((t) => t.value === type)?.label ?? type;
}

/** 后端状态名直接展示会露出实现细节；这里把大小写与别名收敛成一张表。 */
const STATUS_VIEWS: Record<string, { label: string; tone: 'ok' | 'warn' | 'bad' | 'info' | 'muted' }> = {
  pending: { label: '等待中', tone: 'muted' },
  paused: { label: '已暂停', tone: 'warn' },
  queued: { label: '排队中', tone: 'muted' },
  analyzing: { label: '解析中', tone: 'info' },
  downloading: { label: '下载中', tone: 'info' },
  processing: { label: '处理中', tone: 'info' },
  done: { label: '已完成', tone: 'ok' },
  finished: { label: '已完成', tone: 'ok' },
  completed: { label: '已完成', tone: 'ok' },
  success: { label: '已完成', tone: 'ok' },
  error: { label: '失败', tone: 'bad' },
  failed: { label: '失败', tone: 'bad' },
  canceled: { label: '已取消', tone: 'muted' },
  cancelled: { label: '已取消', tone: 'muted' },
};

export function statusView(status: string): { label: string; tone: 'ok' | 'warn' | 'bad' | 'info' | 'muted' } {
  return STATUS_VIEWS[status] ?? { label: status || '未知', tone: 'muted' };
}

const TERMINAL = new Set(['done', 'finished', 'completed', 'success', 'error', 'failed', 'canceled', 'cancelled']);
const RETRYABLE = new Set(['error', 'failed', 'canceled', 'cancelled']);

export function isTerminal(status: string): boolean {
  return TERMINAL.has(status);
}

export function canCancel(status: string): boolean {
  // 已结束的任务没有「取消」这个动作，按钮不显示比禁用更省一次误读。
  return !isTerminal(status);
}

export function canRetry(status: string): boolean {
  return RETRYABLE.has(status);
}

export function clampProgress(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.max(0, Math.min(100, value));
}

export function formatDuration(seconds?: number): string {
  if (seconds === undefined || !Number.isFinite(seconds) || seconds < 0) return '—';
  const total = Math.floor(seconds);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const pad = (n: number) => String(n).padStart(2, '0');
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`;
}

/** 后端的时间既可能是 ISO 串也可能是秒/毫秒戳，显示层统一收口。 */
export function formatCreatedAt(value: unknown): string {
  if (value === null || value === undefined || value === '') return '—';
  const ms =
    typeof value === 'number'
      ? value < 1e11
        ? value * 1000
        : value
      : typeof value === 'string'
        ? Date.parse(value)
        : NaN;
  if (!Number.isFinite(ms) || ms <= 0) return String(value);
  return new Date(ms).toLocaleString('zh-CN', {
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    hour12: false,
  });
}

export function formatLabel(format: DownloaderFormat): string {
  const parts = [format.resolution_label, format.ext?.toUpperCase(), format.note].filter(Boolean);
  return parts.length ? parts.join(' · ') : '默认格式';
}
