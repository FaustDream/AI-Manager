import type { Manifest } from '@/app/router';

export const manifest: Manifest = {
  id: 'sessions',
  title: '会话',
  icon: 'sessions',
  order: 4,
  group: '账号',
  note: '跨平台会话库：浏览、预览、删除与恢复',
  fluid: true,
  // 已并入「技能 MCP」页的会话标签，不再占一级导航位；页面组件仍由那边复用。
  hidden: true,
};
