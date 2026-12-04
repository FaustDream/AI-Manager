// 展示格式化：时间一律本地时区紧凑格式（契约 18），大小 / 金额给人读。
export function fmtTime(iso: string | number | null | undefined): string {
  if (iso === null || iso === undefined || iso === '') return '—';
  const date = typeof iso === 'number' ? new Date(iso) : new Date(iso);
  if (Number.isNaN(date.getTime())) return '—';
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

export function fmtSize(bytes: number | null | undefined): string {
  if (bytes === null || bytes === undefined) return '—';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  return `${(bytes / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

/**
 * 积分 / 金额：**整数不带小数，非整数保留至多两位**（与后端 `trim_f64` 同一口径）。
 *
 * 两轮教训合成这一版：
 *   - 早先「整数不带小数」是对的，但实现把带分的实数（1417.84）也省成整数，对不上账；
 *   - 2.0.14 改成「固定两位小数」，1417.84 是对了，整数却全变成 9683.00——小数位全是 0，
 *     一眼看去像脏数据。
 *   - 现在：整数显示 `9683`，带分显示 `1417.84`，两种都对。过万/过亿仍换中文单位。
 */
export function fmtAmount(value: number | null | undefined): string {
  if (value === null || value === undefined) return '—';
  const abs = Math.abs(value);
  if (abs >= 1e8) return `${trimAmount(value / 1e8)}亿`;
  if (abs >= 1e4) return `${trimAmount(value / 1e4)}万`;
  return trimAmount(value);
}

/// 整数不带小数位；非整数保留至多两位（去掉末尾多余的 0）。
function trimAmount(n: number): string {
  if (Number.isInteger(n)) return String(n);
  return String(Number(n.toFixed(2)));
}

/**
 * 积分完整值：固定两位小数、不换「万/亿」。
 *
 * 账号中心的积分要能逐位核对——「1.01万」只给个量级，对账时还得点开详情；
 * 积分制平台统一用这一口径，与 fmtAmount 的「给人读」短单位分开，
 * 免得改了全局格式化把统计页、详情的读数一起带偏。
 */
export function fmtCreditFull(value: number | null | undefined): string {
  if (value === null || value === undefined) return '—';
  return value.toFixed(2);
}

export function fmtDelta(value: number | null | undefined): string {
  if (value === null || value === undefined) return '—';
  const sign = value > 0 ? '+' : '';
  return `${sign}${fmtAmount(value)}`;
}

/**
 * Token 量级：与积分同口径，过亿读「亿」、过万读「万」。
 * B / M 这类英文单位在中文界面里要心算一层，用量动辄十亿级，直接给亿更好读。
 */
export function fmtTokens(value: number | null | undefined): string {
  if (value === null || value === undefined) return '—';
  const abs = Math.abs(value);
  if (abs >= 1e8) return `${(value / 1e8).toFixed(2)}亿`;
  if (abs >= 1e4) return `${(value / 1e4).toFixed(2)}万`;
  return String(Math.round(value));
}

/** 精确值：换算成亿会丢位数，需要原数时（悬浮提示）用它。 */
export function fmtTokensExact(value: number | null | undefined): string {
  if (value === null || value === undefined) return '—';
  return Math.round(value).toLocaleString('en-US');
}

/** 坐标轴刻度用的短单位：8亿 / 2.5亿 / 5000万 —— 去掉多余的 0，刻度才不会互相挤。 */
export function fmtTokensShort(value: number | null | undefined): string {
  if (value === null || value === undefined) return '—';
  const abs = Math.abs(value);
  const trim = (n: number) => String(Number(n.toFixed(2)));
  if (abs >= 1e8) return `${trim(value / 1e8)}亿`;
  if (abs >= 1e4) return `${trim(value / 1e4)}万`;
  return trim(value);
}

/** 只到日：到期日这类信息看「哪一天」就够，带时分反而占地方。 */
export function fmtDay(iso: string | number | null | undefined): string {
  if (iso === null || iso === undefined || iso === '') return '—';
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return '—';
  const pad = (n: number) => String(n).padStart(2, '0');
  const md = `${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
  return date.getFullYear() === new Date().getFullYear()
    ? md
    : `${date.getFullYear()}-${md}`;
}

/** 完整年月日：凭据到期这类「跨年也要看清」的日期，别省年份。 */
export function fmtFullDay(iso: string | number | null | undefined): string {
  if (iso === null || iso === undefined || iso === '') return '—';
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return '—';
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

/** 距今天还有几天（按自然日算，今天到期 = 0，已过期 < 0）。 */
export function daysUntil(iso: string | number | null | undefined): number | null {
  if (iso === null || iso === undefined || iso === '') return null;
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return null;
  const start = new Date();
  start.setHours(0, 0, 0, 0);
  const end = new Date(date);
  end.setHours(0, 0, 0, 0);
  return Math.round((end.getTime() - start.getTime()) / 86_400_000);
}

/** 额度重置倒计时：与客户端卡片的「23小时8分钟后重置」同一口径。 */
export function fmtCountdown(
  target: number | null | undefined,
  now: number = Date.now(),
): string {
  if (target === null || target === undefined) return '—';
  const diff = target - now;
  if (diff <= 0) return '10分钟内重置';
  const hours = Math.floor(diff / 3_600_000);
  const minutes = Math.floor((diff % 3_600_000) / 60_000);
  if (hours > 0) return `${hours}小时${minutes}分钟后重置`;
  if (minutes > 0) return `${minutes}分钟后重置`;
  return '10分钟内重置';
}

/** 耗时：低于 1 秒给毫秒，超过给秒。日志与执行动作共用一套口径。 */
export function fmtMs(ms: number | null | undefined): string {
  if (ms === null || ms === undefined) return '—';
  return ms < 1000 ? `${ms}ms` : `${(ms / 1000).toFixed(2)}s`;
}
