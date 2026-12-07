// 登录失败原因分类：把后端 message 归到可操作的几类，界面据此给出「下一步」。
//
// 后端 message 是具体中文原因（见 app/orders/login.rs、app/cdp.rs、app/orders/session.rs、
// app/net.rs），这里只按关键词归类，不改后端类型；分类不到时原样展示 message，避免丢信息。
//
// 关键取舍：本机 CDP / 浏览器 / profile 占用的问题都归 port，不归 timeout——用户看到
// 「确认手机网络」会查错方向。真正要查手机网络的只有扫码等待的「登录超时」。

export type LoginHintKind =
  | 'port'
  | 'browser'
  | 'network'
  | 'expired'
  | 'timeout'
  | 'verify'
  | 'manual'
  | 'unknown';

export interface LoginHint {
  kind: LoginHintKind;
  title: string;
  action: string;
}

interface Rule {
  kind: LoginHintKind;
  keywords: string[];
  title: string;
  action: string;
}

// 顺序即优先级。network 必须排在 timeout 前：`网络请求失败：请求超时` 同时含两词，
// 应判为网络/代理问题而非扫码超时；port 的 `浏览器响应超时` 同理。
const RULES: Rule[] = [
  {
    kind: 'network',
    keywords: ['网络请求失败', '连不上服务器', '代理'],
    title: '网络或代理不通',
    action: '检查系统代理与网络后重试（代理没开时会一直连不上）',
  },
  {
    // profile 被上一次会话占着：不是浏览器坏了，而是当前任务还没结束。
    kind: 'port',
    keywords: ['上一个浏览器会话没有退出', '浏览器窗口还在用着'],
    title: '浏览器窗口被占用',
    action: '等当前抓取或登录结束后重试；若确认没有任务在跑，关掉残留的浏览器窗口或重启应用',
  },
  {
    // 本机浏览器 / CDP 的其余问题：统一提示收掉残留窗口再试。
    kind: 'port',
    keywords: [
      '调试端口',
      '10061',
      '连不上浏览器',
      '启动浏览器失败',
      '调试地址',
      'WebSocket 握手失败',
      '浏览器响应超时',
      '页面加载超时',
      '浏览器连接已断开',
      '浏览器通信失败',
      '浏览器调试失败',
      '浏览器没有可用的页面',
      '页面脚本执行失败',
      '未就绪',
    ],
    title: '浏览器没能启动',
    action: '关掉残留的浏览器窗口后重试；若一直失败，重启应用',
  },
  {
    kind: 'browser',
    keywords: ['没有找到可用的 Chrome'],
    title: '没有可用的浏览器',
    action: '安装 Chrome 或 Edge 后重试',
  },
  {
    kind: 'verify',
    keywords: ['没写进本机', '被平台撤销', '二次校验'],
    title: '登录没有生效',
    action: '重新扫码；如仍失败，先在浏览器里正常登录一次该平台',
  },
  {
    kind: 'manual',
    keywords: ['没能提取到二维码', '二维码提取失败'],
    title: '二维码没能取到',
    action: '点「重试」重新获取；浏览器窗口始终保持后台，不会弹出',
  },
  {
    kind: 'expired',
    keywords: ['二维码已过期'],
    title: '二维码已过期',
    action: '点「重新获取二维码」',
  },
  {
    // 只留给扫码等待超时；本机 CDP / 页面超时已由 port 收走。
    kind: 'timeout',
    keywords: ['登录超时'],
    title: '登录超时',
    action: '确认手机网络正常后重试',
  },
];

/**
 * 把后端登录失败原因归类成可展示的「标题 + 下一步」。
 *
 * `state` 只在没有可分类 message 时兜底：后端目前把过期也走 failed，但类型里保留了
 * expired，这里对 `expired` 状态仍给出过期提示。
 */
export function loginHint(message: string | null | undefined, state?: string): LoginHint {
  const text = message ?? '';
  for (const rule of RULES) {
    if (rule.keywords.some((keyword) => text.includes(keyword))) {
      return { kind: rule.kind, title: rule.title, action: rule.action };
    }
  }
  if (state === 'expired') {
    return { kind: 'expired', title: '二维码已过期', action: '点「重新获取二维码」' };
  }
  return { kind: 'unknown', title: text || '登录失败', action: '重试；若持续失败请查看日志' };
}
