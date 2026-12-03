// 列定义表（§3.3 的核心）：数据 → 单元格全在这张表里，加一列 = 加一行。
// 列宽持久化键 ui.columns 也按这里的 key 存，既有配置直接可用。
//
// 每列只答一个问题，别让它们互相重复：
//   凭据到期   = 本机存没存凭据、凭据到哪天为止（剩余天数不在这里说）。
//                它只是凭据的到期信息：切换登录靠的是本机保存的凭据文件，
//                不是这个日期——名字诚实一点少一半误解。
//   积分 / 配额 = 余额；额度型平台（ZCode）显示最紧窗口的剩余百分比
//   签到       = 今天签没签
// 积分批次的到期日属于「点开这一行才关心」的细节，
// 放进详情（最近到期 + 批次表）比在列表里挤一列更清楚，列表也少一列宽度。
// 「状态」列已并入登录态与积分：它只能区分「正常 / 查询失败」，
// 而 error 从来没被填充过，等于永远显示「正常」——白占一列。
import type { AccountView } from '@/lib/types';
import type { IconName } from '@/components/ui/icons';
import { daysUntil, fmtCreditFull, fmtDay, fmtFullDay, fmtTime } from '@/lib/format';
import { creditUnit } from './credit-unit';
import {
  FEATURE_CHECKIN,
  featurePlatform,
  type FeatureOn,
} from '@/lib/features';

export const WEB_LOGIN_SOURCE = '浏览器登录';

export const webLoginUsable = (a: Pick<AccountView, 'requires_checkin'>): string =>
  a.requires_checkin
    ? '签到、积分余额、猫猫旅行与云端校验'
    : '积分余额与云端校验';

export type Cell = {
  /** 主行文字。空串 = 只画图标：状态已由图标表达，文字只在 title 里留一份 */
  text: string;
  /** 第二行小字：日期、原因这类补充信息，主行放结论 */
  sub?: string;
  tone?: 'ok' | 'warn' | 'bad' | 'muted';
  title?: string;
  /** 行内小图标（IconPark）。列定义只存名字，渲染时由页面取组件。 */
  icon?: IconName;
};

export interface ColumnDefEx {
  key: string;
  header: string;
  /** 列头悬停说明：口径容易被误读的列（凭据到期 / 积分）在这里一句话说清 */
  headerTitle?: string;
  width: number;
  min: number;
  /** errors：本次刷新拿到的查询失败原因（运行时状态，不落库）；
   *  onFeature：平台功能开关（设置 → 各软件功能）。缺省 = 全开，
   *  给纯函数单测与「矩阵还没取回来」两种情况用。 */
  cell: (a: AccountView, errors: Record<string, string>, onFeature?: FeatureOn) => Cell;
}

/** 凭据剩余天数：今天到期算 0，已过期是负数。只用来上色，不显示。 */
const leftDays = (a: AccountView) => daysUntil(a.expires_at);

export const FAIL_LABEL: Record<string, string> = {
  auth_expired: '登录失效',
  rate_limited: '平台限流',
  activity_closed: '活动未开放',
  provider: '平台错误',
  io: '网络错误',
  invalid: '配置无效',
};

/**
 * 环境性失败：网络不通 / 平台限流。
 *
 * 这类问题跟凭据、跟账号都没有关系（换台机器、等十分钟自己就好），
 * 所以**不参与「这个账号坏了」的判定**——不染红凭据列，也不进「需处理」排序。
 * 后端自 2.0.16 起干脆不把它们写进账号健康；这里再兜一层，
 * 是为了让修复前落库的 `io` 记录也不再显示成红字。
 */
export const TRANSIENT_FAIL = new Set(['io', 'rate_limited']);

/** 账号级健康标记：停用 / 最近失败，叠加在登录态单元格上。 */
const decorateHealth = (a: AccountView, cell: Cell): Cell => {
  if (!a.enabled) {
    return {
      ...cell,
      sub: '已停用',
      tone: 'muted',
      title: [
        '已停用：不参与定时任务（每日签到、账号状态刷新、积分刷新）；手动单账号操作仍可执行',
        cell.title,
      ]
        .filter(Boolean)
        .join('\n'),
    };
  }
  if (!a.last_fail_kind) return cell;

  const label = FAIL_LABEL[a.last_fail_kind] ?? a.last_fail_kind;
  const at = a.last_fail_at ? fmtTime(a.last_fail_at) : '';

  // 网络 / 限流：只做一句不打扰的说明，不改颜色——凭据本身没有任何问题
  if (TRANSIENT_FAIL.has(a.last_fail_kind)) {
    return {
      ...cell,
      sub: `上次查询${label}，与凭据无关`,
      title: [
        `上次查询失败是${label}${at ? `（${at}）` : ''}，属于环境问题，与凭据无关；下一轮会自动重试。`,
        a.last_ok_at ? `上次成功：${fmtTime(a.last_ok_at)}` : '',
        cell.title,
      ]
        .filter(Boolean)
        .join('\n'),
    };
  }

  return {
    ...cell,
    sub: `最近失败：${label}${at ? `（${at}）` : ''}`,
    tone: 'bad',
    title: [
      `最近失败（${label}），上次成功：${a.last_ok_at ? fmtTime(a.last_ok_at) : '无记录'}`,
      cell.title,
    ]
      .filter(Boolean)
      .join('\n'),
  };
};

/**
 * 登录态：结论由后端按**各平台自己声明的凭据形态**算好（`a.login`），这里只渲染。
 *
 * 为什么不再自己拼日期：WorkBuddy 是可切换的档案包、豆包是粘贴的 Cookie、
 * Trae 是设备绑定只读、ima 只存 refresh token、ZCode 的令牌没有 exp——
 * 压成一个日期列读起来全一样，用户分不清哪个号能切、哪个号只是网页登录。
 * `login` 为空（诊断/导出路径没装饰）时回落旧日期渲染，不猜。
 */
const loginCell = (a: AccountView): Cell => {
  const state = a.login;
  if (!state) return legacyLoginCell(a);
  const days = leftDays(a);
  // 第二行只放凭据形态——它是区分各平台的那一条信息，窄窗口下也不会被截断。
  // 到期日不挤在这里：窄窗口表格会把列压到 90px，日期首当其冲被省略号吃掉。
  // 日期该出现的地方是它本身就是结论的时候（已过期 / 3 天内到期，主行自带），
  // 其余情况进 tooltip，鼠标悬停读得到完整四位年份。
  return decorateHealth(a, {
    text: state.label,
    sub: state.shape.label,
    tone: LOGIN_TONE[state.kind],
    icon: LOGIN_ICON[state.kind],
    title: [
      state.detail,
      state.shape.multi_account ? '一份凭据一个账号，多账号并存互不覆盖' : '',
      state.expires_at
        ? `凭据到期：${fmtFullDay(state.expires_at)}${
            days === null
              ? ''
              : days < 0
                ? ` · 已过期 ${Math.abs(days)} 天`
                : ` · 剩 ${days} 天`
          }`
        : '',
      state.switchable
        ? state.expires_at
          ? '可一键切换到客户端；到期后需在客户端重新登录一次，再回来刷新凭据'
          : '可一键切换到客户端'
        : '',
      state.shape.expiry_known ? '' : '这个平台不下发凭据到期时间',
    ]
      .filter(Boolean)
      .join('\n'),
  });
};

const LOGIN_TONE: Record<string, Cell['tone']> = {
  current: 'ok',
  saved: undefined,
  expiring_soon: 'warn',
  expired: 'bad',
  unknown_expiry: 'muted',
  not_saved: 'warn',
  failed: 'bad',
};

const LOGIN_ICON: Record<string, IconName> = {
  current: 'check',
  expired: 'warning',
  not_saved: 'warning',
  failed: 'warning',
};

/** 回落：后端没给登录态时（诊断/导出路径）仍按老口径显示到期日。 */
const legacyLoginCell = (a: AccountView): Cell => {
  if (!a.has_secret) {
    return decorateHealth(a, {
      text: '未保存',
      tone: 'warn',
      title: '本机账号库里没有这个账号的登录凭据：不能一键切换，也不参与自动签到',
    });
  }
  if (!a.expires_at) {
    return decorateHealth(a, {
      text: '有效期未知',
      tone: 'muted',
      title: '平台没有提供登录凭据的到期时间（例如 ZCode 的令牌不含 exp），只能确认凭据已加密存在本机',
    });
  }
  const days = leftDays(a);
  const when = fmtFullDay(a.expires_at);
  if (days !== null && days < 0) {
    return decorateHealth(a, {
      text: `${when} 已过期`,
      tone: 'bad',
      title: `登录凭据已于 ${when} 过期（过期 ${Math.abs(days)} 天），需要在客户端重新登录一次，下次启动自动扫描会补存`,
    });
  }
  return decorateHealth(a, {
    text: `${when} 到期`,
    tone: days !== null && days <= 3 ? 'warn' : undefined,
    title: `登录凭据有效至 ${when}（不是积分到期）`,
  });
};

/** 积分与配额共用一列：额度型账号没有「积分」，显示最紧窗口的剩余百分比。 */
const creditCell = (a: AccountView, errors: Record<string, string>): Cell => {
  const error = errors[a.iid];
  // 积分制平台统一显示完整数值到两位小数：1.01万 这种缩写在账号中心要逐位对账，
  // 详情/统计页仍用 fmtAmount 的短单位口径，互不干扰。
  const balance = fmtCreditFull(a.balance);
  const unit = creditUnit(a.platform);
  const quota = Object.entries(a.quota ?? {});
  // 豆包回的是平台口径的**累计**体验额度（不是剩余可用），title 里必须说清，
  // 否则「1800」会被当成还能用 1800。
  const balanceTitle =
    a.platform === 'doubao'
      ? '豆包平台口径的累计体验额度（含已消耗），不是剩余可用；官方规则：赠送额度自发放起 30 天有效'
      : a.balance === null
        ? '还没查到余额，点「签到 · 积分」拉一次'
        : `平台实时返回的可用${unit} / 额度余额`;

  let cell: Cell;
  if (quota.length === 0) {
    cell = {
      text: balance,
      title: balanceTitle,
    };
  } else {
    const [name, used] = quota.reduce((worst, item) => (item[1] > worst[1] ? item : worst));
    const left = Math.max(0, 100 - used);
    cell = {
      text: a.balance === null ? `剩 ${Math.round(left)}%` : `${balance} · 剩 ${Math.round(left)}%`,
      tone: left <= 10 ? 'bad' : left <= 30 ? 'warn' : 'muted',
      title: [
        a.balance === null ? `额度型账号，没有${unit}余额` : `${unit}余额 ${balance}`,
        ...quota.map(([key, value]) => `${key}：已用 ${value.toFixed(0)}%，剩 ${Math.max(0, 100 - value).toFixed(0)}%`),
        `最紧的是「${name}」`,
      ].join('\n'),
    };
  }

  // 一次查询失败不该把库里已有的数值抹掉：主行照旧，另用第二行与 title 说明原因。
  if (!error) return cell;
  return {
    ...cell,
    sub: '本次查询失败',
    tone: 'bad',
    title: [error, cell.title].filter(Boolean).join('\n'),
  };
};

/**
 * 最近一笔积分到期：主行给日期，10 天内的合计金额退到 tooltip。
 *
 * 列表这一格回答的是「什么时候开始亏」，不是「一共多少」——
 * 合计金额挤在卡片里要心算，具体批次本来就该点开详情看。
 * 只用平台返回的批次：本工具台账只记发放不记消耗，积分用完后它仍留着旧到期日，
 * 拿它兜底会让「余额 0」和「即将到期 700」同时出现在屏幕上。
 */
const expiringCell = (a: AccountView): Cell => {
  const at = a.lot_expires_at;
  if (at === null || at === undefined) {
    return { text: '—', tone: 'muted', title: '还没有批次数据：点「签到 · 积分」拉一次' };
  }
  const amount = a.expiring_10d;
  const soon = amount !== null && amount !== undefined && amount > 0;
  return {
    text: fmtDay(at),
    tone: soon ? 'warn' : 'muted',
    title: [
      `最近一笔积分到期：${fmtFullDay(at)}`,
      soon ? `未来 10 天内合计 ${fmtCreditFull(amount)} 到期（只算平台还剩的批次）` : '10 天内没有要过期的积分',
      '具体批次见详情',
    ].join('\n'),
  };
};

const checkinCell = (
  a: AccountView,
  _errors: Record<string, string>,
  onFeature?: FeatureOn,
): Cell => {
  // 平台没有签到玩法（或用户在设置里关掉了「显示签到」）就整格留空。
  // 不再画那个叉号：没有的功能不该在页面上占一个图标，叉号只会被读成「签到失败了」。
  if (!a.requires_checkin) {
    return {
      text: '',
      title:
        a.platform === 'doubao'
          ? '豆包不在本工具签到：领取接口会被风控，签到请去豆包客户端'
          : '这个平台没有签到玩法',
    };
  }
  if (onFeature && !onFeature(featurePlatform(a.platform, a.iid), FEATURE_CHECKIN)) {
    return { text: '', title: '已在「设置 → 各软件功能」里关掉这个软件的签到入口' };
  }
  // 图标已经把「签没签到」说完了，主行不再重复写字：文字进 title，鼠标悬停仍读得到。
  // 唯一保留文字的是「约 HH:MM」——那是下次自动签到的时间，不是签到状态本身。
  if (a.checked_in === true) return { text: '', tone: 'ok', icon: 'check', title: '今天已签到' };
  if (a.checked_in === false)
    return { text: '', tone: 'warn', icon: 'clock', title: '今天还没签到' };
  if (a.next_at)
    return {
      text: `约 ${fmtTime(a.next_at)}`,
      tone: 'muted',
      icon: 'clock',
      title: '下次自动签到时间',
    };
  // 「待查询」= 平台没给出今天的签到结论（活动未开放 / 这次查询失败），不是「没签」。
  // 点「签到 · 积分」会重查一次；ima 这类算力与签到同源的平台，刷积分就会带回结论。
  return {
    text: '',
    tone: 'muted',
    icon: 'loading',
    title: '平台没有返回今天的签到状态：可能活动未开放，或这次查询失败。点「签到 · 积分」重试一次',
  };
};

export const COLUMNS: ColumnDefEx[] = [
  { key: 'platform', header: '平台', width: 142, min: 90, cell: (a) => ({ text: a.platform_label }) },
  {
    key: 'name',
    header: '昵称',
    width: 168,
    min: 80,
    cell: (a) => ({
      text: a.name,
      title: a.source ? `凭据来源：${a.source}` : undefined,
    }),
  },
  {
    key: 'login',
    header: '登录态',
    // 口径速查：这一列答「这个号现在是什么登录状态」，第二行说清凭据形态。
    // 各平台的凭据不是一回事，结论由后端按平台算，界面不自己拼日期。
    headerTitle:
      '按平台各自的凭据形态给出的登录结论（当前登录 / 可切换 / 已过期 / 未保存…）；第二行是凭据形态与到期日，与积分到期无关',
    width: 176,
    min: 130,
    cell: loginCell,
  },
  {
    key: 'credit',
    header: '积分 / 配额',
    headerTitle: '积分 = 平台返回的可用余额；配额 = 额度型平台最紧窗口的剩余百分比',
    width: 128,
    min: 90,
    cell: creditCell,
  },
  {
    key: 'expiring',
    header: '最近到期',
    headerTitle:
      '平台返回的批次里，最近一笔积分的到期日；悬停可看未来 10 天内的合计金额',
    width: 118,
    min: 96,
    cell: expiringCell,
  },
  {
    key: 'checkin',
    header: '签到',
    headerTitle: '今天签没签到。图标即结论，悬停看原因；「约 HH:MM」是下次自动签到时间',
    width: 104,
    min: 70,
    cell: checkinCell,
  },
];
