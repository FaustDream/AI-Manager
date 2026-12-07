// 卡片信息区的文字口径：摘要行由哪些段组成、各段文字与颜色，以及 CodeBuddy 的结论词。
import { describe, expect, it } from 'vitest';
import { fmtDay, fmtFullDay } from '@/lib/format';
import type { AccountLoginState, AccountView, CodebuddyEnd, LoginStateKind } from '@/lib/types';
import { cardSummary, codebuddyEndText, loginDotTone, tokenState, type SummaryInput } from './card-presentation';
import { COLUMNS } from './columns';

const cellOf = (key: 'login' | 'credit' | 'expiring' | 'checkin') => COLUMNS.find((c) => c.key === key)!;

const loginState = (over: Partial<AccountLoginState> = {}): AccountLoginState => ({
  kind: 'current',
  label: '当前登录',
  detail: '这就是客户端现在登录的账号',
  shape: {
    kind: 'profile_pack',
    label: '会话档案包',
    noun: '登录档案',
    multi_account: true,
    switchable: true,
    expiry_known: true,
    note: '一个账号一份完整会话档案',
  },
  current: true,
  switchable: true,
  expires_at: null,
  ...over,
});

/** 账号列表里的行一律带后端装饰好的登录态；回落路径（login 为 null）由个别用例显式指定。 */
const account = (over: Partial<AccountView> = {}): AccountView =>
  ({
    iid: 'workbuddy:u1',
    platform: 'workbuddy',
    enabled: true,
    balance: 10140,
    quota: {},
    login: loginState(),
    ...over,
  }) as unknown as AccountView;

/** 从今天起第 n 天的零点：结论不受跑测试的时刻影响，跨月跨年也不差一天。 */
const midnightIn = (days: number): number => {
  const date = new Date();
  date.setDate(date.getDate() + days);
  date.setHours(0, 0, 0, 0);
  return date.getTime();
};

/** 按卡片真实的取值路径喂给 cardSummary：单元格一律来自列定义，不手写 Cell。 */
const summaryOf = (
  row: AccountView,
  token?: SummaryInput['token'],
  creditLabel = '积分',
  errors: Record<string, string> = {},
) =>
  cardSummary({
    creditLabel,
    credit: cellOf('credit').cell(row, errors),
    legacyLogin: row.login ? undefined : cellOf('login').cell(row, {}),
    token,
    checkin: cellOf('checkin').cell(row, {}),
    expiring: cellOf('expiring').cell(row, {}),
    login: cellOf('login').cell(row, {}),
    enabled: row.enabled,
    failKind: row.last_fail_kind,
  });

describe('loginDotTone：登录胶囊的色点', () => {
  it('七种结论各有归宿，「凭据已保存」是中性色而不是「未知」的浅灰', () => {
    const expected: Record<LoginStateKind, string> = {
      current: 'ok',
      expiring_soon: 'warn',
      not_saved: 'warn',
      expired: 'bad',
      failed: 'bad',
      unknown_expiry: 'muted',
      saved: 'neutral',
    };
    for (const [kind, tone] of Object.entries(expected)) {
      expect(loginDotTone(kind as LoginStateKind)).toBe(tone);
    }
  });
});

describe('cardSummary：摘要行由哪些段组成', () => {
  it('按 积分 → Token → 签到 → 到期 排列，文字与颜色沿用列定义', () => {
    const at = midnightIn(6);
    const row = account({ lot_expires_at: at, expiring_10d: 170, requires_checkin: true, checked_in: true });
    expect(summaryOf(row, tokenState({ value: midnightIn(27), error: false }))).toEqual([
      { key: 'credit', label: '积分', text: '10140.00' },
      { key: 'token', text: 'Token 剩 27 天', tone: 'muted' },
      { key: 'checkin', text: '已签到', tone: 'ok' },
      { key: 'expiring', text: `积分 ${fmtDay(at)} 到期`, tone: 'warn' },
    ]);
  });

  it('到期段用平实说法替换列名「最近到期」，并跟着这一组的积分口径走', () => {
    const at = midnightIn(40);
    const row = account({ lot_expires_at: at, expiring_10d: 0 });
    const summary = summaryOf(row, undefined, '算力');
    expect(summary).toEqual([
      { key: 'credit', label: '算力', text: '10140.00' },
      { key: 'expiring', text: `算力 ${fmtDay(at)} 到期`, tone: 'muted' },
    ]);
  });

  it('积分查询失败不抹掉余额：段文字仍是余额，颜色随列定义染红', () => {
    const summary = summaryOf(account(), null, '积分', { 'workbuddy:u1': 'HTTP 401' });
    expect(summary).toEqual([{ key: 'credit', label: '积分', text: '10140.00', tone: 'bad' }]);
  });

  it('空值不占位：没有 Token / 签到 / 到期 / 故障时只剩积分一段', () => {
    expect(summaryOf(account())).toEqual([{ key: 'credit', label: '积分', text: '10140.00' }]);
  });

  it('余额没取到时积分也不占位：格式化函数给的「—」是占位符，不是结论', () => {
    expect(summaryOf(account({ balance: null }))).toEqual([]);
  });

  it('只返回有值的段：渲染层在段间画「·」，不会画出首尾或连续的分隔符', () => {
    const row = account({ requires_checkin: true, checked_in: false });
    const summary = summaryOf(row, tokenState({ value: midnightIn(27), error: false }));
    expect(summary.map((segment) => segment.text).join(' · ')).toBe('10140.00 · Token 剩 27 天 · 未签到');
    for (const segment of summary) expect(segment.text.trim()).not.toBe('');
  });
});

describe('cardSummary：后端没给登录态的回落路径', () => {
  it('不画胶囊也不丢信息：列定义按旧口径算的结论照旧进摘要行', () => {
    const at = midnightIn(5);
    expect(summaryOf(account({ login: null, has_secret: true, expires_at: at }))).toEqual([
      { key: 'credit', label: '积分', text: '10140.00' },
      { key: 'login', text: `${fmtFullDay(at)} 到期` },
    ]);
    expect(summaryOf(account({ login: null, has_secret: true, expires_at: null }))[1]).toEqual({
      key: 'login',
      text: '有效期未知',
      tone: 'muted',
    });
  });

  it('正常路径不产生 login 段：登录结论由名字行的胶囊表达', () => {
    expect(summaryOf(account()).map((segment) => segment.key)).toEqual(['credit']);
  });
});

describe('摘要行里的签到与 Token', () => {
  const checkinOf = (row: AccountView) => summaryOf(row).find((segment) => segment.key === 'checkin');

  it('签到只回答今天签没签：已签到 / 未签到 / 待查询', () => {
    expect(checkinOf(account({ requires_checkin: true, checked_in: true }))).toEqual({
      key: 'checkin',
      text: '已签到',
      tone: 'ok',
    });
    expect(checkinOf(account({ requires_checkin: true, checked_in: false }))).toEqual({
      key: 'checkin',
      text: '未签到',
      tone: 'warn',
    });
    expect(checkinOf(account({ requires_checkin: true, checked_in: null }))).toEqual({
      key: 'checkin',
      text: '待查询',
      tone: 'muted',
    });
  });

  it('平台没有签到玩法时不画签到段', () => {
    expect(checkinOf(account({ requires_checkin: false }))).toBeUndefined();
  });

  it('Token 沿用 tokenState 的文字与颜色', () => {
    expect(tokenState({ value: midnightIn(27), error: false })).toEqual({ text: 'Token 剩 27 天', tone: 'muted' });
    expect(tokenState({ value: midnightIn(2), error: false })).toEqual({ text: 'Token 剩 2 天', tone: 'warn' });
    expect(tokenState({ value: midnightIn(-3), error: false })).toEqual({ text: 'Token 已过期 3 天', tone: 'bad' });
    expect(tokenState({ value: null, error: false }).text).toBe('Token 无到期');
    expect(tokenState({ value: undefined, error: false }).text).toBe('Token 读取中');
    expect(tokenState({ value: null, error: true })).toEqual({ text: 'Token 待查询', tone: 'warn' });
  });

  it('不可切换的账号没有 Token 读数，摘要行不谈 Token', () => {
    const summary = summaryOf(account(), null);
    expect(summary.map((segment) => segment.key)).toEqual(['credit']);
  });
});

describe('cardSummary：健康说明', () => {
  const healthOf = (row: AccountView) => summaryOf(row).find((segment) => segment.key === 'health');

  it('非瞬态失败：文字原样取登录列的第二行，用 bad 色', () => {
    const row = account({
      last_fail_kind: 'auth_expired',
      last_fail_at: new Date(2026, 11, 4, 10, 22).getTime(),
    });
    const loginCell = cellOf('login').cell(row, {});
    expect(loginCell.sub).toContain('登录失效');
    expect(healthOf(row)).toEqual({ key: 'health', text: loginCell.sub, tone: 'bad' });
  });

  it('网络 / 限流与凭据无关：照说，但不染红——哪怕登录结论本身是红的', () => {
    const row = account({
      login: loginState({ kind: 'expired', label: '2026-11-01 已过期' }),
      last_fail_kind: 'io',
    });
    const loginCell = cellOf('login').cell(row, {});
    expect(loginCell.tone).toBe('bad');
    expect(loginCell.sub).toContain('与凭据无关');
    expect(healthOf(row)).toEqual({ key: 'health', text: loginCell.sub, tone: 'muted' });
  });

  it('没出过故障时登录列的第二行是凭据形态，不当健康说明画出来', () => {
    const row = account();
    expect(cellOf('login').cell(row, {}).sub).toBe('会话档案包');
    expect(healthOf(row)).toBeUndefined();
  });

  it('停用已有名字行的「已停用」胶囊，摘要行不重复一遍', () => {
    const row = account({ enabled: false, last_fail_kind: 'auth_expired' });
    expect(cellOf('login').cell(row, {}).sub).toBe('已停用');
    expect(healthOf(row)).toBeUndefined();
  });

  it('回落路径下健康说明照常：它来自健康装饰，不依赖登录结论', () => {
    const row = account({ login: null, last_fail_kind: 'rate_limited' });
    const loginCell = cellOf('login').cell(row, {});
    expect(loginCell.sub).toContain('平台限流');
    expect(healthOf(row)).toEqual({ key: 'health', text: loginCell.sub, tone: 'muted' });
  });
});

describe('codebuddyEndText：CodeBuddy 一端的结论词', () => {
  const end = (over: Partial<CodebuddyEnd> = {}): CodebuddyEnd => ({
    installed: true,
    has_login: false,
    is_current: false,
    ...over,
  });

  it('没安装', () => {
    expect(codebuddyEndText(end({ installed: false }))).toEqual({ text: '未安装', tone: 'muted' });
  });

  it('装了但没登录', () => {
    expect(codebuddyEndText(end())).toEqual({ text: '未登录', tone: 'warn' });
  });

  it('登录的正是本账号', () => {
    expect(codebuddyEndText(end({ has_login: true, is_current: true }))).toEqual({
      text: '当前登录',
      tone: 'ok',
    });
  });

  it('登的是别的账号：说「其他账号」，不笼统成已登录', () => {
    expect(codebuddyEndText(end({ has_login: true }))).toEqual({ text: '其他账号', tone: 'neutral' });
  });
});
