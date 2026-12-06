import type { Manifest } from '@/app/router';

export const manifest: Manifest = {
  id: 'hub',
  title: '技能 MCP',
  icon: 'hub',
  order: 3,
  group: '账号',
  note: '技能与 MCP 分发、会话查看都在这一页',
  fluid: true,
  // 已并入「账号中心」的「技能与 MCP」子标签，不再占一级导航位；页面组件由那边原样复用。
  hidden: true,
};
