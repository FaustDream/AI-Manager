import { describe, expect, it } from 'vitest';
import { loginHint } from './login-hint';

describe('loginHint', () => {
  it('调试端口连不上（含 os error 10061）→ port', () => {
    const hint = loginHint(
      '连不上浏览器调试端口：由于目标计算机积极拒绝，无法连接。 (os error 10061)',
    );
    expect(hint.kind).toBe('port');
    expect(hint.title).toBe('浏览器没能启动');
    expect(hint.action).toContain('关掉残留的浏览器窗口');
  });

  it('只有「调试端口」关键词也能归到 port', () => {
    const hint = loginHint('浏览器调试端口一直没就绪，请重试');
    expect(hint.kind).toBe('port');
    expect(hint.title).toBe('浏览器没能启动');
  });

  it('本机 CDP「浏览器响应超时」→ port，不归 timeout', () => {
    const hint = loginHint('浏览器响应超时（Runtime.evaluate）');
    expect(hint.kind).toBe('port');
    expect(hint.title).toBe('浏览器没能启动');
    expect(hint.action).not.toContain('手机');
  });

  it('PC 侧「页面加载超时」→ port，不归 timeout', () => {
    const hint = loginHint('页面加载超时');
    expect(hint.kind).toBe('port');
    expect(hint.action).not.toContain('手机');
  });

  it('profile 被上一个会话占着 → port（占用），提示等任务结束/关残留窗口', () => {
    const hint = loginHint('上一个浏览器会话没有退出（窗口可能还在后台），请稍后重试或重启应用');
    expect(hint.kind).toBe('port');
    expect(hint.title).toBe('浏览器窗口被占用');
    expect(hint.action).toContain('等当前抓取或登录结束');
    expect(hint.action).toContain('关掉残留的浏览器窗口');
  });

  it('平台窗口还在用着 → port（占用）', () => {
    const hint = loginHint('京东的浏览器窗口还在用着（正在抓取或登录），请等当前任务结束再试');
    expect(hint.kind).toBe('port');
    expect(hint.title).toBe('浏览器窗口被占用');
    expect(hint.action).toContain('等当前抓取或登录结束');
  });

  it('启动浏览器 / 握手 / 连接类错误 → port', () => {
    for (const message of [
      '启动浏览器失败：os error 2',
      '调试地址无效：bad url',
      'WebSocket 握手失败：unexpected',
      '浏览器连接已断开',
      '浏览器通信失败：io',
      '浏览器调试失败：CDP 错误',
      '浏览器没有可用的页面',
      '页面脚本执行失败：boom',
      '签名器未就绪（页面可能改版）',
    ]) {
      expect(loginHint(message).kind, message).toBe('port');
    }
  });

  it('找不到 Chrome / Edge → browser', () => {
    const hint = loginHint('没有找到可用的 Chrome / Edge，请安装后再试');
    expect(hint.kind).toBe('browser');
    expect(hint.title).toBe('没有可用的浏览器');
    expect(hint.action).toBe('安装 Chrome 或 Edge 后重试');
  });

  it('「网络请求失败：请求超时」→ network，不归 timeout', () => {
    const hint = loginHint('网络请求失败：请求超时');
    expect(hint.kind).toBe('network');
    expect(hint.title).toBe('网络或代理不通');
    expect(hint.action).toContain('代理');
  });

  it('「连不上服务器（网络或代理）」→ network', () => {
    const hint = loginHint('网络请求失败：连不上服务器（网络或代理）');
    expect(hint.kind).toBe('network');
    expect(hint.title).toBe('网络或代理不通');
    expect(hint.action).toContain('系统代理');
  });

  it('二维码已过期 → expired', () => {
    const hint = loginHint('二维码已过期，请刷新');
    expect(hint.kind).toBe('expired');
    expect(hint.action).toBe('点「重新获取二维码」');
  });

  it('扫码「登录超时」→ timeout，才提示查手机网络', () => {
    const hint = loginHint('登录超时，请重新发起登录');
    expect(hint.kind).toBe('timeout');
    expect(hint.title).toBe('登录超时');
    expect(hint.action).toBe('确认手机网络正常后重试');
  });

  it('登录态没写进本机 → verify', () => {
    const hint = loginHint('已确认登录，但登录态没写进本机（请重新扫码）');
    expect(hint.kind).toBe('verify');
    expect(hint.action).toContain('先在浏览器里正常登录一次');
  });

  it('登录态被平台撤销（二次校验）→ verify', () => {
    const hint = loginHint('登录态写入后被平台撤销（可能触发了二次校验），请重新扫码');
    expect(hint.kind).toBe('verify');
  });

  it('二维码提取失败 → manual，提示重试且不承诺弹窗', () => {
    const hint = loginHint('京东二维码提取失败，请重试');
    expect(hint.kind).toBe('manual');
    expect(hint.action).toContain('重试');
    expect(hint.action).not.toContain('弹出的浏览器窗口');
  });

  it('其它原因 → unknown，title 用原始 message', () => {
    const message = '平台接口返回异常';
    const hint = loginHint(message);
    expect(hint.kind).toBe('unknown');
    expect(hint.title).toBe(message);
    expect(hint.action).toBe('重试；若持续失败请查看日志');
  });

  it('message 为空且未知 → unknown，title 兜底为「登录失败」', () => {
    const hint = loginHint('');
    expect(hint.kind).toBe('unknown');
    expect(hint.title).toBe('登录失败');
  });

  it('message 为空但 state=expired → expired', () => {
    const hint = loginHint(null, 'expired');
    expect(hint.kind).toBe('expired');
    expect(hint.action).toBe('点「重新获取二维码」');
  });
});
