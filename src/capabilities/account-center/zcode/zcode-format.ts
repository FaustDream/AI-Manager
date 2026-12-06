// ZCode 账号库的展示口径：额度量级、已用百分比、有效期与状态文案都收在这一个文件。
// 全部是纯函数，进位 / 缺总量 / 过期这些边界由同目录的测试钉住；组件只负责摆位置，
// 不在别处各写一套换算。
import { fmtFullDay, fmtTime } from '@/lib/format';
import type {
  AccountView,
  ClaimOutcome,
  QuotaBatchReport,
  ZcodeAccountResult,
  ZcodeCaptchaRequest,
  ZcodeEligibility,
  ZcodePlanQuota,
  ZcodeQuotaOverview,
  ZcodeState,
  ZcodeSwitchReport,
} from '@/lib/types';

// ── 用量与总量 ──────────────────────────────────────────────────────────────

/** 量级体系：中文（亿 / 万）或英文（B / M / K）。 */
export type AmountScale = 'cn' | 'en';

/** 固定两位再抹掉尾零：`1.00` 读作 `1`，`91.20` 读作 `91.2`。 */
function trim(n: number): string {
  return String(Number(n.toFixed(2)));
}

function valid(value: number | null | undefined): value is number {
  return typeof value === 'number' && Number.isFinite(value);
}

/**
 * 中文量级：≥1e8 读「亿」、≥1e4 读「万」、其余给原数。
 * 与 `fmtTokens` 同一取舍——中文界面里 M / K 要多心算一层，token 用量直接给亿更好读。
 * 每档只按自己的除数取整，所以 9999.9999 万读作 `10000万`，不会跨档跳成 `1亿`。
 */
export function fmtCnAmount(value: number | null | undefined): string {
  if (!valid(value)) return '—';
  const abs = Math.abs(value);
  if (abs >= 1e8) return `${trim(value / 1e8)}亿`;
  if (abs >= 1e4) return `${trim(value / 1e4)}万`;
  return trim(value);
}

/** 英文量级：≥1e9 读「B」、≥1e6 读「M」、≥1e3 读「K」、其余给原数。 */
export function fmtEnAmount(value: number | null | undefined): string {
  if (!valid(value)) return '—';
  const abs = Math.abs(value);
  if (abs >= 1e9) return `${trim(value / 1e9)}B`;
  if (abs >= 1e6) return `${trim(value / 1e6)}M`;
  if (abs >= 1e3) return `${trim(value / 1e3)}K`;
  return trim(value);
}

/**
 * 一条额度该用哪套量级：看接口给的单位文案。
 * 单位本身写作 `5M` / `100K` 的，说明平台就是按英文量级描述这份额度的，已用与总量
 * 沿用同一套（`3.2M/5M` 才对得上号）；其余（`1亿`、`次`、空）一律中文量级。
 */
export function quotaScale(unit: string | null | undefined): AmountScale {
  return /^\s*\d+(?:\.\d+)?\s*[kmb]\b/i.test(unit ?? '') ? 'en' : 'cn';
}

/** `已用/总量`。缺总量时右边留 `—`：已用是多少仍然有信息，不该跟着一起藏起来。 */
export function fmtQuotaPair(
  used: number | null | undefined,
  total: number | null | undefined,
  unit?: string | null | undefined,
): string {
  const fmt = quotaScale(unit) === 'en' ? fmtEnAmount : fmtCnAmount;
  return `${fmt(used)}/${fmt(total)}`;
}

// ── 已用百分比 ──────────────────────────────────────────────────────────────

export type QuotaTone = 'ok' | 'warn' | 'bad';

/** 已用达到这个比例转提醒色、再高转警示色（按取整后的整数百分比较）。 */
const QUOTA_WARN_PERCENT = 70;
const QUOTA_BAD_PERCENT = 90;
/** 有效期还剩不到这么多天转提醒色。 */
const EXPIRY_WARN_MS = 7 * 86_400_000;

export interface QuotaUsage {
  /** 0–100 的整数；读不到任何可算的数时为 null */
  percent: number | null;
  tone: QuotaTone;
}

/**
 * 已用百分比及其语气色。接口给了 `percent_used` 就以它为准，没给再由 used / total 推；
 * 语气按**取整后**的数字判，否则 89.5% 会显示成「90%」却是提醒色。
 */
export function quotaUsage(plan: Pick<ZcodePlanQuota, 'used' | 'total' | 'percent_used'>): QuotaUsage {
  // 后端读不到百分比时可能下发 null / NaN，类型上是 number，这里按运行时的值判
  let raw: number | null = null;
  if (valid(plan.percent_used)) raw = plan.percent_used;
  else if (valid(plan.used) && valid(plan.total) && plan.total > 0) raw = (plan.used / plan.total) * 100;
  if (raw === null) return { percent: null, tone: 'ok' };
  const percent = Math.min(100, Math.max(0, Math.round(raw)));
  return {
    percent,
    tone: percent >= QUOTA_BAD_PERCENT ? 'bad' : percent >= QUOTA_WARN_PERCENT ? 'warn' : 'ok',
  };
}

/** 进度条与读屏用的名字：档位 + 模型，两者都空时退回套餐名。 */
export function planTitle(plan: ZcodePlanQuota): string {
  return [plan.tier?.trim(), plan.model?.trim()].filter(Boolean).join(' ') || plan.name || '额度';
}

/** 读账号行上的额度快照；`plans` 不是数组也按「没有数据」处理，免得一行坏数据带崩整组卡片。 */
export function quotaOf(row: AccountView): ZcodeQuotaOverview | null {
  const quota = (row as AccountView & { zcode_quota?: ZcodeQuotaOverview | null }).zcode_quota;
  if (!quota || !Array.isArray(quota.plans)) return null;
  return quota;
}

/** 没有额度行可画时那一句说明：读到错误给原因，从没刷过提示去刷，读到但没有套餐就照实说。 */
export function quotaNote(quota: ZcodeQuotaOverview | null): string | null {
  if (!quota) return '点刷新获取实时额度';
  if (quota.error && quota.error.trim()) return quota.error;
  if (quota.plans.length === 0) return '当前账号没有可显示的套餐额度';
  return null;
}

/** 批量刷新额度的结果话术（卡片上一次只刷一个账号）。 */
export function quotaRefreshText(report: QuotaBatchReport): string {
  const extra = report.message && report.message.trim() ? `：${report.message}` : '';
  if (report.failed > 0) return `额度刷新失败${extra}`;
  if (report.refreshed === 0) return `没有刷新任何账号${extra}`;
  return '额度已更新';
}

// ── 时间 ────────────────────────────────────────────────────────────────────

/** `YYYY-MM-DD HH:mm`。年月日与时分各自复用 format 里已有的函数拼出，不另写一套日期换算。 */
export function fmtDateTime(ms: number | null | undefined): string {
  const day = fmtFullDay(ms);
  if (day === '—') return '—';
  // fmtTime 给的是 `MM-DD HH:mm`，日期段已由 fmtFullDay 出，只取它的时分段
  const clock = fmtTime(ms).split(' ')[1];
  return clock ? `${day} ${clock}` : day;
}

/** 额度行尾的重置时间；没有就返回空串，行尾不占位。 */
export function fmtResetAt(ms: number | null | undefined): string {
  const text = fmtDateTime(ms);
  return !text || text === '—' ? '' : `至 ${text}`;
}

/**
 * 有效期的语气：已过期给警示色，7 天内到期给提醒色，其余不着色。
 * 读不到时刻返回 null——「有效期未知」是中性信息，不该用颜色吓人。
 */
export function expiryTone(
  expiresAt: number | null | undefined,
  now: number = Date.now(),
): QuotaTone | null {
  if (!valid(expiresAt)) return null;
  if (expiresAt <= now) return 'bad';
  if (expiresAt <= now + EXPIRY_WARN_MS) return 'warn';
  return null;
}

/** 倒计时 `mm:ss`，给「还剩多久」这类界面计时用；已过时刻给 `00:00`。 */
export function fmtRemaining(ms: number | null | undefined, now: number = Date.now()): string {
  if (!valid(ms)) return '';
  const left = Math.max(0, Math.ceil((ms - now) / 1000));
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(Math.floor(left / 60))}:${pad(left % 60)}`;
}

// ── 状态与账号行 ────────────────────────────────────────────────────────────

export interface ZcodeStatusView {
  text: string;
  /** 运行中为绿点，未运行为灰点；还在读状态时为 null（不画点） */
  tone: 'ok' | 'muted' | null;
  /** 客户端里有登录、但账号库里没有对应的条目 */
  unsaved: boolean;
}

/**
 * 状态胶囊的文案。客户端在跑但没登录时把「未登录」带出来：
 * 只写「运行中」的话，「保存登录」灰着会让人以为是按钮坏了。
 */
export function zcodeStatus(
  state: Pick<ZcodeState, 'zcode_running' | 'live_logged_in' | 'live_in_library'> | null | undefined,
): ZcodeStatusView {
  const unsaved = !!state && state.live_logged_in && !state.live_in_library;
  if (!state) return { text: '正在读取 ZCode 状态…', tone: null, unsaved: false };
  if (state.zcode_running) {
    return {
      text: state.live_logged_in ? 'ZCode 运行中' : 'ZCode 运行中 · 未登录',
      tone: 'ok',
      unsaved,
    };
  }
  return { text: 'ZCode 未运行', tone: 'muted', unsaved };
}

/** 账号名：别名优先，其次原始昵称，都没有时退回 iid，保证卡片上总有东西可认。 */
export function zcodeDisplayName(row: Pick<AccountView, 'iid' | 'name' | 'alias'>): string {
  return row.alias?.trim() || row.name?.trim() || row.iid;
}

const LEGACY_NAME = /^zcode\s*账号$/i;
const LEGACY_IID = 'zcode:zcode 账号';

/**
 * 识别不出的旧记录：早期版本解不开客户端凭据时，把「ZCode 账号」当成了显示名和 account_id。
 * 这种行没有可用的登录身份，切换 / 刷新都会失败，只适合让用户确认后删除。
 */
export function isLegacyZcodeRow(row: Pick<AccountView, 'iid' | 'name'>): boolean {
  // 字段缺失时按空串比：判定函数不该因为一行坏数据把整组卡片带崩
  return LEGACY_NAME.test(row.name ?? '') || (row.iid ?? '').toLowerCase() === LEGACY_IID;
}

/**
 * 国内 / 国际版标签。账号库里国际族的 account_id 带 `@zai` 后缀——这是后端身份模块留下的
 * 唯一记号，平台名对两版是同一个「ZCode」；没有后缀与存量的 `@zai_cn` 都是国内族。
 * 识别不出身份的旧记录两版都谈不上，不打标签。
 */
export function zcodeEditionLabel(row: Pick<AccountView, 'iid' | 'name'>): '国内' | '国际' | null {
  if (isLegacyZcodeRow(row)) return null;
  return (row.iid ?? '').toLowerCase().endsWith('@zai') ? '国际' : '国内';
}

// ── 动作结果的话术 ──────────────────────────────────────────────────────────

/** 「保存登录」的结果话术：已在账号库时说清这次只是更新了凭据，没有新增条目。 */
export function captureText(result: ZcodeAccountResult): string {
  const name = result.name || '该账号';
  if (!result.ok) return result.message || '没有保存当前登录';
  if (result.duplicate) return `当前登录已在账号库中：「${name}」，已更新它的凭据`;
  return `已保存当前登录为「${name}」`;
}

/**
 * 切换结果：后端的 message 为主体，结构化事实（是否热切换、关没关客户端、原登录存成了谁）
 * 接在后面——这几件是用户事后最想核对的，不能只剩一句「成功」。
 */
export function switchSummary(report: ZcodeSwitchReport): string {
  const name = report.name || '该账号';
  if (report.already_active) return `「${name}」已是当前登录`;
  const bits = [
    report.hot ? '热切换，未重启客户端' : '',
    report.killed ? '已关闭运行中的 ZCode' : '',
    report.preserved_as ? `原登录已自动保存为「${report.preserved_as}」` : '',
  ].filter(Boolean);
  const head = report.message.trim() || `已切换到「${name}」`;
  return bits.length > 0 ? `${head}\n${bits.join(' · ')}` : head;
}

/** 「刷新资格」的汇总：先说结论，异常的账号最多点名两个，其余只报个数。 */
export function eligibilitySummary(list: ZcodeEligibility[]): string {
  const claimable = list.filter((item) => item.plans.length > 0).length;
  const head = `已刷新 ${list.length} 个账号，${claimable} 个有可领套餐`;
  const issues = list.flatMap((item) => {
    const name = item.name || '该账号';
    if (item.error) return [`「${name}」刷新失败：${item.error}`];
    // 资格没激活成功时查到的「无可领」不可信，要单独说出来
    if (!item.activated) return [`「${name}」活动资格未激活`];
    return [];
  });
  if (issues.length === 0) return head;
  const shown = issues.slice(0, 2).join('\n');
  const more = issues.length > 2 ? `\n…另 ${issues.length - 2} 个账号有异常` : '';
  return `${head}\n${shown}${more}`;
}

/** 领取成功的话术：生效时刻还没到时说「将于 … 生效」，否则给有效期。 */
export function claimResultText(outcome: ClaimOutcome, account: string, now: number = Date.now()): string {
  const name = outcome.name || '活动套餐';
  const effective = fmtDateTime(outcome.effective_at);
  const until = fmtDateTime(outcome.ends_at);
  const when =
    outcome.effective_at > now && effective !== '—'
      ? `，将于 ${effective} 生效`
      : until === '—'
        ? ''
        : `，有效期至 ${until}`;
  return `已为「${account}」领取「${name}」${when}`;
}

/** 验证弹窗要处理的一次领取请求（手动领取与自动领取推送共用这个形状）。 */
export interface ZcodeCaptchaTarget {
  iid: string;
  planId: string;
  planName: string;
  accountName: string;
  /** 由自动领取触发（后端经 SSE 请求这次验证） */
  auto: boolean;
  /** 这次请求的截止时刻（毫秒），过期后不再提交；手动领取没有服务端截止时刻，传 null */
  expiresAt: number | null;
}

/**
 * 把后端推来的验证请求整理成弹窗要的形状。不合法或已过期的返回 null：
 * 过了截止时刻后端不再接受，再让用户去点一次验证只会白等。
 */
export function captchaTargetOf(payload: unknown, now: number = Date.now()): ZcodeCaptchaTarget | null {
  if (!payload || typeof payload !== 'object') return null;
  const p = payload as Partial<ZcodeCaptchaRequest>;
  if (!p.iid || !p.plan_id) return null;
  const expiresAt = typeof p.expires_at === 'number' ? p.expires_at : null;
  if (expiresAt !== null && expiresAt <= now) return null;
  return {
    iid: p.iid,
    planId: p.plan_id,
    planName: p.plan_name || p.plan_id,
    accountName: p.account_name || p.iid,
    auto: p.auto !== false,
    expiresAt,
  };
}

const PROXY_SCHEME = /^(?:http|socks5):\/\//i;

/**
 * 代理地址的即时校验，逐步口径与后端 `zcode::settings::validate_proxy_url` 一致：
 * `http://host:port` 或 `socks5://host:port`，必须带端口，不支持账号密码，不带路径。
 * 两边各判各的会让输入框放行、提交才被打回（开关还会连带存不上），所以这里跟后端同严。
 * 留空是合法的（表示清除），返回 null。
 */
export function proxyUrlError(raw: string): string | null {
  const url = raw.trim();
  if (!url) return null;
  const match = PROXY_SCHEME.exec(url);
  if (!match) return '代理地址需以 http:// 或 socks5:// 开头';
  const rest = url.slice(match[0].length);
  if (rest.includes('@')) return '代理地址不能带账号密码';
  if (rest.includes('/') || rest.includes('\\')) return '代理地址只写主机和端口，不带路径';
  const colon = rest.lastIndexOf(':');
  if (colon < 0) return '代理地址必须带端口（如 :7890）';
  const host = rest.slice(0, colon);
  const port = rest.slice(colon + 1);
  // IPv6 要写成方括号，否则地址里的冒号会和端口分隔符混淆
  const bracketed = host.startsWith('[') && host.endsWith(']') && host.length > 2;
  if (!host || (!bracketed && (host.includes(' ') || host.includes(':')))) {
    return '代理主机格式不正确';
  }
  if (!/^\d+$/.test(port)) return `代理端口「${port}」不是数字`;
  const number = Number(port);
  if (number < 1 || number > 65535) return `代理端口 ${number} 超出范围（1-65535）`;
  return null;
}
