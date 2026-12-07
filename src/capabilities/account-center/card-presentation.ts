// 账号卡片信息区的文字口径：纯函数，与 React 解耦，便于单测。
//
// 名字行下面原先是带边框的指标格（积分 | 登录态 | 凭据形态 / Token | 签到 | 最近到期）。
// 格子的标签是内部口径，读的人得先弄清「登录态」「凭据形态」各指什么；改成：
// 登录结论挪到名字行做胶囊，其余只把有值的结论连成一句短句——空值不占位，也不留破折号。
import { daysUntil, fmtDay } from '@/lib/format';
import type { CodebuddyEnd, LoginStateKind } from '@/lib/types';
import { TRANSIENT_FAIL, type Cell } from './columns';

export type Tone = NonNullable<Cell['tone']>;

/** 色点的口径：比文字色多一档「中性」——有结论，但不带任何警示（如「登录态已保存」）。 */
export type DotTone = Tone | 'neutral';

const LOGIN_DOT: Record<LoginStateKind, DotTone> = {
  current: 'ok',
  expiring_soon: 'warn',
  not_saved: 'warn',
  expired: 'bad',
  failed: 'bad',
  unknown_expiry: 'muted',
  saved: 'neutral',
};

/** 登录胶囊的色点：只按后端给的结论种类上色。账号健不健康另有健康说明那一段去说。 */
export function loginDotTone(kind: LoginStateKind): DotTone {
  return LOGIN_DOT[kind] ?? 'neutral';
}

/**
 * Token 有效期：只给「完整凭据 + 平台可写回」的账号显示。
 * 与登录形态到期分开读——这里只认 token 自带的 exp，刷新也只是重扫客户端取最新值。
 */
export function tokenState(token: { value: number | null | undefined; error: boolean }): {
  text: string;
  tone: Cell['tone'];
} {
  const expiry = token.value;
  const days = daysUntil(expiry ?? null);
  const text = token.error
    ? 'Token 待查询'
    : expiry === undefined
      ? 'Token 读取中'
      : expiry === null
        ? 'Token 无到期'
        : days === null
          ? `Token ${fmtDay(expiry)}`
          : days < 0
            ? `Token 已过期 ${Math.abs(days)} 天`
            : `Token 剩 ${days} 天`;
  const tone: Cell['tone'] =
    token.error || (days !== null && days >= 0 && days <= 3)
      ? 'warn'
      : days !== null && days < 0
        ? 'bad'
        : 'muted';
  return { text, tone };
}

/** 签到结论的文字面：只回答「今天签没签」，不再显示下次可签时刻。 */
export function checkinText(cell?: Cell): string | undefined {
  if (!cell) return undefined;
  if (cell.text) return cell.text;
  if (cell.tone === 'ok') return '已签到';
  if (cell.tone === 'warn') return '未签到';
  // 没有 tone 也没有文字 = 这个平台没有签到玩法（列定义里已整格留空），不占位
  return cell.tone === 'muted' ? '待查询' : undefined;
}

/** 格式化函数对空值统一给「—」：那是占位符，不是结论，不配在摘要行占一段。 */
const hasValue = (text: string | null | undefined): boolean => !!text && text !== '—';

export interface SummaryInput {
  /** 积分在这一组里叫什么（积分 / 算力），与组头同一个口径 */
  creditLabel: string;
  credit?: Cell;
  /** 后端没给登录态（诊断 / 导出路径）时传入：列定义按旧口径算的结论，照旧显示、不猜 */
  legacyLogin?: Cell;
  /** 只对可切换账号有值（见 tokenState）；其余账号不谈 Token */
  token?: { text: string; tone: Cell['tone'] } | null;
  checkin?: Cell;
  expiring?: Cell;
  /** 登录列的单元格：这里只取它第二行的健康说明 */
  login?: Cell;
  enabled: boolean;
  failKind: string | null;
}

export interface SummarySegment {
  key: 'credit' | 'login' | 'token' | 'checkin' | 'expiring' | 'health';
  /** 段文字；空段不会出现，所以渲染层在段间画分隔符不会画出首尾或连续的分隔符 */
  text: string;
  tone?: Cell['tone'];
  /** 标签在前、数字在后的段（积分）：渲染时标签小字、数字放大 */
  label?: string;
}

/** 摘要行由哪些段组成：按固定顺序只留有值的段。 */
export function cardSummary(input: SummaryInput): SummarySegment[] {
  const { creditLabel, credit, legacyLogin, token, checkin, expiring, login, enabled, failKind } =
    input;
  const out: SummarySegment[] = [];
  if (credit && hasValue(credit.text)) {
    out.push({ key: 'credit', label: creditLabel, text: credit.text, tone: credit.tone });
  }
  if (legacyLogin?.text) {
    out.push({ key: 'login', text: legacyLogin.text, tone: legacyLogin.tone });
  }
  if (token?.text) out.push({ key: 'token', text: token.text, tone: token.tone });
  // 签到列只用图标表达结论，文字面在这里补
  const checkinWords = checkinText(checkin);
  if (checkinWords) out.push({ key: 'checkin', text: checkinWords, tone: checkin?.tone });
  // 「最近到期」是内部列名；它说的是最近一批积分从哪天开始作废
  if (expiring && hasValue(expiring.text)) {
    out.push({ key: 'expiring', text: `${creditLabel} ${expiring.text} 到期`, tone: expiring.tone });
  }
  // 健康说明原样取登录列的第二行（decorateHealth 写的那句），这里不自己拼话术。
  // 停用已有名字行的「已停用」胶囊；没出过故障时那一行是凭据形态——两种都不算健康说明。
  if (enabled && failKind && login?.sub) {
    out.push({
      key: 'health',
      text: login.sub,
      tone: TRANSIENT_FAIL.has(failKind) ? 'muted' : 'bad',
    });
  }
  return out;
}

export interface CodebuddyEndText {
  text: string;
  tone: DotTone;
}

/**
 * CodeBuddy 一端（IDE / 插件）的结论词。
 * 登的是别的账号时要说「其他账号」：用户要分的正是「登的是不是这个号」，笼统成「已登录」等于没说。
 */
export function codebuddyEndText(end: CodebuddyEnd): CodebuddyEndText {
  if (!end.installed) return { text: '未安装', tone: 'muted' };
  if (!end.has_login) return { text: '未登录', tone: 'warn' };
  return end.is_current ? { text: '当前登录', tone: 'ok' } : { text: '其他账号', tone: 'neutral' };
}
