// ZCode 账号库展示口径的契约测试：量级进位、缺总量、过期这些边界只在这里钉一次。
// TZ 由 vitest.config.ts 固定成 Asia/Shanghai，时间断言一律按 +08:00 写。
import { describe, expect, it } from 'vitest';
import {
  captureText,
  captchaTargetOf,
  claimResultText,
  eligibilitySummary,
  expiryTone,
  fmtCnAmount,
  fmtDateTime,
  fmtEnAmount,
  fmtQuotaPair,
  fmtRemaining,
  fmtResetAt,
  isLegacyZcodeRow,
  planTitle,
  proxyUrlError,
  quotaNote,
  quotaOf,
  quotaRefreshText,
  quotaScale,
  quotaUsage,
  switchSummary,
  zcodeDisplayName,
  zcodeEditionLabel,
  zcodeStatus,
} from './zcode-format';
import type {
  AccountView,
  ZcodeAccountResult,
  ZcodeEligibility,
  ZcodePlanQuota,
  ZcodeSwitchReport,
} from '@/lib/types';

// 后端读不到百分比 / 总量时会把 null 塞进类型上是 number 的字段，测试按同样形状构造
const missing = null as unknown as number;

const plan = (patch: Partial<ZcodePlanQuota> = {}): ZcodePlanQuota => ({
  name: 'GLM Coding Max',
  tier: 'Start 5.4',
  model: 'GLM-5.4',
  used: 0,
  total: null,
  unit: '1亿',
  percent_used: 0,
  resets_at: null,
  ...patch,
});

describe('fmtCnAmount / fmtEnAmount', () => {
  it('亿 / 万各按自己的除数取整，进位不跨档', () => {
    expect(fmtCnAmount(1e8)).toBe('1亿');
    expect(fmtCnAmount(3e8)).toBe('3亿');
    expect(fmtCnAmount(1.25e8)).toBe('1.25亿');
    // 第三位是 4：舍掉之后尾零要抹干净
    expect(fmtCnAmount(1.004e8)).toBe('1亿');
    expect(fmtCnAmount(1e4)).toBe('1万');
    expect(fmtCnAmount(15000)).toBe('1.5万');
    expect(fmtCnAmount(9.12e7)).toBe('9120万');
    // 9999.9999 万进位后仍是「万」档，不能读成 1亿（那会把 99.99% 说成 100%）
    expect(fmtCnAmount(99999999)).toBe('10000万');
  });

  it('不足一万的给原数，最多两位小数', () => {
    expect(fmtCnAmount(0)).toBe('0');
    expect(fmtCnAmount(9999)).toBe('9999');
    expect(fmtCnAmount(9999.5)).toBe('9999.5');
  });

  it('英文量级 B / M / K，进位同样不跨档', () => {
    expect(fmtEnAmount(1e9)).toBe('1B');
    expect(fmtEnAmount(9.12e7)).toBe('91.2M');
    expect(fmtEnAmount(5e6)).toBe('5M');
    expect(fmtEnAmount(1500)).toBe('1.5K');
    expect(fmtEnAmount(999)).toBe('999');
    expect(fmtEnAmount(999999999)).toBe('1000M');
  });

  it('空值与非数给占位符，不输出 NaN / Infinity', () => {
    for (const bad of [null, undefined, Number.NaN, Number.POSITIVE_INFINITY]) {
      expect(fmtCnAmount(bad)).toBe('—');
      expect(fmtEnAmount(bad)).toBe('—');
    }
  });
});

describe('fmtQuotaPair', () => {
  it('单位写作 M / K 时已用与总量沿用英文量级', () => {
    expect(quotaScale('5M')).toBe('en');
    expect(quotaScale('100K')).toBe('en');
    expect(quotaScale(' 1.5b ')).toBe('en');
    expect(fmtQuotaPair(5e6, 5e6, '5M')).toBe('5M/5M');
    expect(fmtQuotaPair(3.2e6, 5e6, '5M')).toBe('3.2M/5M');
  });

  it('单位是中文、次数或没给时用中文量级', () => {
    expect(quotaScale('1亿')).toBe('cn');
    expect(quotaScale('次')).toBe('cn');
    expect(quotaScale('')).toBe('cn');
    expect(quotaScale(null)).toBe('cn');
    expect(quotaScale(undefined)).toBe('cn');
    // 没有数字的 M 不算量级记号
    expect(quotaScale('M')).toBe('cn');
    expect(fmtQuotaPair(1e8, 1e8, '1亿')).toBe('1亿/1亿');
    expect(fmtQuotaPair(9.12e7, 1e8, '1亿')).toBe('9120万/1亿');
    expect(fmtQuotaPair(5e6, 5e6)).toBe('500万/500万');
  });

  it('缺总量时右边留占位符，已用照常显示', () => {
    expect(fmtQuotaPair(91200, null)).toBe('9.12万/—');
    expect(fmtQuotaPair(null, 5e6, '5M')).toBe('—/5M');
    expect(fmtQuotaPair(missing, missing, '5M')).toBe('—/—');
  });
});

describe('quotaUsage', () => {
  it('以接口给的百分比为准，并夹在 0–100', () => {
    // 已用 97% 超过 90% 的警示线，语气是 bad；这条断言只看取值本身没被 used / total 改写
    expect(quotaUsage(plan({ percent_used: 97 }))).toEqual({ percent: 97, tone: 'bad' });
    expect(quotaUsage(plan({ percent_used: 120 }))).toEqual({ percent: 100, tone: 'bad' });
    expect(quotaUsage(plan({ percent_used: -3 }))).toEqual({ percent: 0, tone: 'ok' });
    // 接口明确给了 0 就不拿 used / total 覆盖它
    expect(quotaUsage(plan({ percent_used: 0, used: 80, total: 100 }))).toEqual({
      percent: 0,
      tone: 'ok',
    });
  });

  it('语气按取整后的数字判：显示 90% 的就是警示色', () => {
    expect(quotaUsage(plan({ percent_used: 69.4 })).tone).toBe('ok');
    expect(quotaUsage(plan({ percent_used: 69.5 }))).toEqual({ percent: 70, tone: 'warn' });
    expect(quotaUsage(plan({ percent_used: 89.5 }))).toEqual({ percent: 90, tone: 'bad' });
    expect(quotaUsage(plan({ percent_used: 70 })).tone).toBe('warn');
    expect(quotaUsage(plan({ percent_used: 90 })).tone).toBe('bad');
  });

  it('没给百分比时由 used / total 推', () => {
    expect(quotaUsage(plan({ percent_used: missing, used: 50, total: 200 }))).toEqual({
      percent: 25,
      tone: 'ok',
    });
    expect(quotaUsage(plan({ percent_used: Number.NaN, used: 150, total: 200 }))).toEqual({
      percent: 75,
      tone: 'warn',
    });
  });

  it('缺总量或总量为 0 时不猜', () => {
    expect(quotaUsage(plan({ percent_used: missing }))).toEqual({ percent: null, tone: 'ok' });
    expect(quotaUsage(plan({ percent_used: missing, used: 10, total: 0 }))).toEqual({
      percent: null,
      tone: 'ok',
    });
    expect(quotaUsage(plan({ percent_used: missing, used: missing, total: 100 }))).toEqual({
      percent: null,
      tone: 'ok',
    });
  });
});

describe('planTitle / quotaOf / quotaNote', () => {
  it('档位 + 模型，缺哪个就只给哪个', () => {
    expect(planTitle(plan())).toBe('Start 5.4 GLM-5.4');
    expect(planTitle(plan({ tier: ' ' }))).toBe('GLM-5.4');
    expect(planTitle(plan({ model: '' }))).toBe('Start 5.4');
    expect(planTitle(plan({ tier: '', model: '' }))).toBe('GLM Coding Max');
    expect(planTitle(plan({ tier: '', model: '', name: '' }))).toBe('额度');
  });

  it('账号行没有额度字段、或字段形状不对时都按「没有数据」处理', () => {
    const bare = { iid: 'zcode:1' } as unknown as AccountView;
    const broken = { iid: 'zcode:1', zcode_quota: { plans: 'x' } } as unknown as AccountView;
    const empty = {
      iid: 'zcode:1',
      zcode_quota: { plans: [], refreshed_at: 0, source: '', error: null },
    } as unknown as AccountView;
    expect(quotaOf(bare)).toBeNull();
    expect(quotaOf(broken)).toBeNull();
    expect(quotaOf(empty)?.plans).toEqual([]);
    expect(quotaNote(null)).toBe('点刷新获取实时额度');
    expect(quotaNote(quotaOf(empty))).toBe('当前账号没有可显示的套餐额度');
  });

  it('读到错误时给原因，有额度行时不再出说明', () => {
    const quota = {
      plans: [],
      refreshed_at: 0,
      source: 'bigmodel.cn/api/monitor',
      error: '令牌已过期',
    };
    expect(quotaNote(quota)).toBe('令牌已过期');
    expect(quotaNote({ ...quota, error: null, plans: [plan()] })).toBeNull();
  });
});

describe('fmtDateTime / fmtResetAt / expiryTone', () => {
  // 2026-12-04T00:00:00Z + 08:00 = 2026-12-04 08:00
  const now = Date.UTC(2026, 11, 4, 0, 0, 0);

  it('年月日时分（TZ 固定 Asia/Shanghai）', () => {
    // 2026-12-04T16:05:00Z + 08:00 = 2026-12-05 00:05
    expect(fmtDateTime(Date.UTC(2026, 11, 4, 16, 5))).toBe('2026-12-05 00:05');
  });

  it('跨年不丢年份', () => {
    // 2026-12-31T16:00:00Z + 08:00 = 2027-01-01 00:00
    expect(fmtDateTime(Date.UTC(2026, 11, 31, 16, 0))).toBe('2027-01-01 00:00');
  });

  it('空值与非法输入给占位符', () => {
    expect(fmtDateTime(null)).toBe('—');
    expect(fmtDateTime(undefined)).toBe('—');
    expect(fmtDateTime(Number.NaN)).toBe('—');
  });

  it('重置时间带「至」，没有时刻就不占位', () => {
    expect(fmtResetAt(Date.UTC(2026, 11, 4, 16, 5))).toBe('至 2026-12-05 00:05');
    expect(fmtResetAt(null)).toBe('');
    expect(fmtResetAt(undefined)).toBe('');
    expect(fmtResetAt(Number.NaN)).toBe('');
  });

  it('到期即算过期：过期为警示，7 天内为提醒，更远的与未知的不着色', () => {
    expect(expiryTone(now - 1, now)).toBe('bad');
    expect(expiryTone(now, now)).toBe('bad');
    expect(expiryTone(now + 3 * 86_400_000, now)).toBe('warn');
    expect(expiryTone(now + 7 * 86_400_000, now)).toBe('warn');
    expect(expiryTone(now + 7 * 86_400_000 + 1, now)).toBeNull();
    expect(expiryTone(null, now)).toBeNull();
    expect(expiryTone(Number.NaN, now)).toBeNull();
  });
});

describe('fmtRemaining', () => {
  const now = Date.UTC(2026, 11, 4, 0, 0, 0);
  it('向上取整到秒：剩 299 秒读作 04:59', () => {
    expect(fmtRemaining(now + 299_000, now)).toBe('04:59');
    expect(fmtRemaining(now + 60_000, now)).toBe('01:00');
  });
  it('已过时刻给 00:00，没有时刻给空串', () => {
    expect(fmtRemaining(now - 5_000, now)).toBe('00:00');
    expect(fmtRemaining(null, now)).toBe('');
    expect(fmtRemaining(undefined, now)).toBe('');
  });
});

describe('zcodeStatus', () => {
  it('还没读到状态时明确说在读，不画点', () => {
    expect(zcodeStatus(null)).toEqual({ text: '正在读取 ZCode 状态…', tone: null, unsaved: false });
    expect(zcodeStatus(undefined)).toEqual({ text: '正在读取 ZCode 状态…', tone: null, unsaved: false });
  });

  it('运行中为绿点，未运行为灰点', () => {
    expect(
      zcodeStatus({ zcode_running: true, live_logged_in: true, live_in_library: true }),
    ).toEqual({ text: 'ZCode 运行中', tone: 'ok', unsaved: false });
    expect(
      zcodeStatus({ zcode_running: false, live_logged_in: false, live_in_library: false }),
    ).toEqual({ text: 'ZCode 未运行', tone: 'muted', unsaved: false });
  });

  it('客户端在跑但没登录时把「未登录」带出来', () => {
    expect(
      zcodeStatus({ zcode_running: true, live_logged_in: false, live_in_library: false }),
    ).toEqual({ text: 'ZCode 运行中 · 未登录', tone: 'ok', unsaved: false });
  });

  it('有登录但不在账号库里 = 未保存的登录，与是否运行无关', () => {
    expect(
      zcodeStatus({ zcode_running: true, live_logged_in: true, live_in_library: false }).unsaved,
    ).toBe(true);
    expect(
      zcodeStatus({ zcode_running: false, live_logged_in: true, live_in_library: false }).unsaved,
    ).toBe(true);
    expect(
      zcodeStatus({ zcode_running: true, live_logged_in: false, live_in_library: false }).unsaved,
    ).toBe(false);
  });
});

describe('账号行', () => {
  it('账号名：别名优先，其次昵称，都没有退回 iid', () => {
    expect(zcodeDisplayName({ iid: 'zcode:1', name: 'u1', alias: '大号' })).toBe('大号');
    expect(zcodeDisplayName({ iid: 'zcode:1', name: 'u1', alias: '  ' })).toBe('u1');
    expect(zcodeDisplayName({ iid: 'zcode:1', name: '', alias: null })).toBe('zcode:1');
  });

  it('识别不出的旧记录：占位名或占位 iid 都算', () => {
    expect(isLegacyZcodeRow({ iid: 'zcode:1', name: 'ZCode 账号' })).toBe(true);
    expect(isLegacyZcodeRow({ iid: 'zcode:1', name: 'ZCode账号' })).toBe(true);
    expect(isLegacyZcodeRow({ iid: 'zcode:ZCode 账号', name: '随便' })).toBe(true);
    expect(isLegacyZcodeRow({ iid: 'zcode:1', name: '大号' })).toBe(false);
  });
});

describe('动作结果的话术', () => {
  const report = (patch: Partial<ZcodeSwitchReport> = {}): ZcodeSwitchReport => ({
    switched: true,
    already_active: false,
    name: '大号',
    preserved_as: null,
    killed: false,
    hot: false,
    message: '',
    ...patch,
  });

  it('保存登录：新增 / 已在库 / 失败三种说法分开', () => {
    const saved = (patch: Partial<ZcodeAccountResult> = {}): ZcodeAccountResult => ({
      ok: true,
      message: '',
      iid: 'zcode:1',
      name: '大号',
      duplicate: false,
      ...patch,
    });
    expect(captureText(saved())).toBe('已保存当前登录为「大号」');
    expect(captureText(saved({ duplicate: true }))).toBe(
      '当前登录已在账号库中：「大号」，已更新它的凭据',
    );
    expect(captureText(saved({ ok: false, message: '客户端里没有登录' }))).toBe('客户端里没有登录');
    expect(captureText(saved({ ok: false }))).toBe('没有保存当前登录');
    expect(captureText(saved({ name: null }))).toBe('已保存当前登录为「该账号」');
  });

  it('切换：目标就是当前登录时只说这一句', () => {
    expect(switchSummary(report({ already_active: true, message: '已是当前' }))).toBe('「大号」已是当前登录');
  });

  it('切换：结构化事实接在主体后面', () => {
    expect(switchSummary(report({ hot: true }))).toBe('已切换到「大号」\n热切换，未重启客户端');
    expect(
      switchSummary(
        report({ killed: true, preserved_as: '原号', message: '切换完成，请重新打开客户端' }),
      ),
    ).toBe('切换完成，请重新打开客户端\n已关闭运行中的 ZCode · 原登录已自动保存为「原号」');
    expect(switchSummary(report({ name: '' }))).toBe('已切换到「该账号」');
  });

  const eligibility = (patch: Partial<ZcodeEligibility> = {}): ZcodeEligibility => ({
    iid: 'zcode:1',
    name: '大号',
    plans: [],
    activated: true,
    error: null,
    ...patch,
  });
  const aPlan = { plan_id: 'p1', name: '', description: '', priority: 0, grants: [], effective_at: 0, campaign: null };

  it('刷新资格：先说结论', () => {
    expect(eligibilitySummary([])).toBe('已刷新 0 个账号，0 个有可领套餐');
    expect(
      eligibilitySummary([eligibility({ plans: [aPlan] }), eligibility({ iid: 'zcode:2' })]),
    ).toBe('已刷新 2 个账号，1 个有可领套餐');
  });

  it('刷新资格：失败的账号点名，最多两个', () => {
    const one = eligibilitySummary([
      eligibility(),
      eligibility({ iid: 'zcode:2', name: '小号', error: '令牌过期' }),
    ]);
    expect(one).toBe('已刷新 2 个账号，0 个有可领套餐\n「小号」刷新失败：令牌过期');

    // 资格没激活成功时查到的「无可领」不可信，要单独说出来
    const two = eligibilitySummary([
      eligibility({ iid: 'zcode:1', activated: false }),
      eligibility({ iid: 'zcode:2', name: '', error: '网络超时' }),
    ]);
    expect(two).toBe(
      '已刷新 2 个账号，0 个有可领套餐\n「大号」活动资格未激活\n「该账号」刷新失败：网络超时',
    );

    const four = eligibilitySummary(
      ['a', 'b', 'c', 'd'].map((iid) => eligibility({ iid, activated: false })),
    );
    expect(four).toBe(
      '已刷新 4 个账号，0 个有可领套餐\n「大号」活动资格未激活\n「大号」活动资格未激活\n…另 2 个账号有异常',
    );
  });

  it('刷新额度：失败与没刷到都要带上原因', () => {
    expect(quotaRefreshText({ total: 1, refreshed: 0, failed: 1, skipped: 0, message: '令牌过期' })).toBe(
      '额度刷新失败：令牌过期',
    );
    expect(quotaRefreshText({ total: 1, refreshed: 0, failed: 0, skipped: 1, message: '' })).toBe(
      '没有刷新任何账号',
    );
    expect(quotaRefreshText({ total: 1, refreshed: 1, failed: 0, skipped: 0, message: '' })).toBe(
      '额度已更新',
    );
  });

  it('领取：生效时刻没到说「将于」，已生效给有效期', () => {
    // 2026-12-04T00:00:00Z + 08:00 = 2026-12-04 08:00
    const now = Date.UTC(2026, 11, 4, 0, 0, 0);
    const ends = Date.UTC(2026, 11, 6, 0, 0, 0);
    expect(
      claimResultText(
        { name: 'Weekend Build', effective_at: now + 3_600_000, ends_at: ends },
        '大号',
        now,
      ),
    ).toBe('已为「大号」领取「Weekend Build」，将于 2026-12-04 09:00 生效');
    expect(
      claimResultText({ name: '', effective_at: now - 1_000, ends_at: ends }, '大号', now),
    ).toBe('已为「大号」领取「活动套餐」，有效期至 2026-12-06 08:00');
  });
});

describe('proxyUrlError', () => {
  it('http 与 socks5 的 host:port 通过，留空表示清除', () => {
    expect(proxyUrlError('')).toBeNull();
    expect(proxyUrlError('   ')).toBeNull();
    expect(proxyUrlError('http://127.0.0.1:7890')).toBeNull();
    expect(proxyUrlError(' socks5://127.0.0.1:1080 ')).toBeNull();
    expect(proxyUrlError('HTTP://proxy.lan:7890')).toBeNull();
    expect(proxyUrlError('http://[::1]:7890')).toBeNull();
    expect(proxyUrlError('socks5://127.0.0.1:1')).toBeNull();
    expect(proxyUrlError('socks5://127.0.0.1:65535')).toBeNull();
  });

  it('协议不对、带账号密码、端口或路径不对都给出具体原因（与后端同严）', () => {
    expect(proxyUrlError('127.0.0.1:7890')).toBe('代理地址需以 http:// 或 socks5:// 开头');
    expect(proxyUrlError('https://127.0.0.1:7890')).toBe('代理地址需以 http:// 或 socks5:// 开头');
    expect(proxyUrlError('http://user:pass@127.0.0.1:7890')).toBe('代理地址不能带账号密码');
    expect(proxyUrlError('http://127.0.0.1:7890/path')).toBe('代理地址只写主机和端口，不带路径');
    expect(proxyUrlError('http://127.0.0.1:7890/')).toBe('代理地址只写主机和端口，不带路径');
    expect(proxyUrlError('http://pro\\xy:7890')).toBe('代理地址只写主机和端口，不带路径');
    // 缺端口在后端会被打回，输入框里就要当场报出来
    expect(proxyUrlError('http://proxy.lan')).toBe('代理地址必须带端口（如 :7890）');
    expect(proxyUrlError('http://127.0.0.1:abc')).toBe('代理端口「abc」不是数字');
    expect(proxyUrlError('http://127.0.0.1:0')).toBe('代理端口 0 超出范围（1-65535）');
    expect(proxyUrlError('http://127.0.0.1:70000')).toBe('代理端口 70000 超出范围（1-65535）');
    expect(proxyUrlError('http://:7890')).toBe('代理主机格式不正确');
    expect(proxyUrlError('http://pro xy:7890')).toBe('代理主机格式不正确');
    // 没加方括号的 IPv6：冒号被当成端口分隔符，主机里还剩冒号
    expect(proxyUrlError('http://::1:7890')).toBe('代理主机格式不正确');
  });
});

describe('zcodeEditionLabel', () => {
  it('国际族按 account_id 的 @zai 后缀识别，其余都是国内族', () => {
    const row = (iid: string, name = 'u') => ({ iid, name });
    expect(zcodeEditionLabel(row('zcode:80000000000000001'))).toBe('国内');
    expect(zcodeEditionLabel(row('zcode:20000001@zai'))).toBe('国际');
    // z.ai 中国区与智谱是同一套账号，归国内族
    expect(zcodeEditionLabel(row('zcode:00000000@zai_cn'))).toBe('国内');
    expect(zcodeEditionLabel(row('zcode:a@other.com'))).toBe('国内');
  });

  it('识别不出身份的旧记录不打版本标签', () => {
    expect(zcodeEditionLabel({ iid: 'zcode:zcode 账号', name: 'ZCode 账号' })).toBeNull();
    expect(zcodeEditionLabel({ iid: 'zcode:90000000000000001', name: 'ZCode 账号' })).toBeNull();
  });
});

describe('captchaTargetOf', () => {
  const now = Date.UTC(2026, 11, 4, 8, 0, 0);

  it('后端推来的验证请求整理成弹窗要的形状，缺的名称回落到 ID', () => {
    expect(
      captchaTargetOf(
        {
          iid: 'zcode:a',
          plan_id: 'p1',
          plan_name: '5.4 上新礼',
          account_name: '大号',
          auto: true,
          expires_at: now + 180_000,
        },
        now,
      ),
    ).toEqual({
      iid: 'zcode:a',
      planId: 'p1',
      planName: '5.4 上新礼',
      accountName: '大号',
      auto: true,
      expiresAt: now + 180_000,
    });
    expect(captchaTargetOf({ iid: 'zcode:a', plan_id: 'p1' }, now)).toEqual({
      iid: 'zcode:a',
      planId: 'p1',
      planName: 'p1',
      accountName: 'zcode:a',
      auto: true,
      expiresAt: null,
    });
    expect(captchaTargetOf({ iid: 'zcode:a', plan_id: 'p1', auto: false }, now)?.auto).toBe(false);
  });

  it('过了截止时刻或缺少账号、套餐的请求直接丢弃', () => {
    const base = { iid: 'zcode:a', plan_id: 'p1' };
    expect(captchaTargetOf({ ...base, expires_at: now - 1 }, now)).toBeNull();
    expect(captchaTargetOf({ ...base, expires_at: now }, now)).toBeNull();
    expect(captchaTargetOf({ plan_id: 'p1' }, now)).toBeNull();
    expect(captchaTargetOf({ iid: 'zcode:a' }, now)).toBeNull();
    expect(captchaTargetOf('zcode:a', now)).toBeNull();
    expect(captchaTargetOf(null, now)).toBeNull();
  });
});
