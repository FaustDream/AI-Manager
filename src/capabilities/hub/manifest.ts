import type { Manifest } from '@/app/router';

export const manifest: Manifest = {
  id: 'hub',
  title: '技能 MCP',
  icon: 'hub',
  order: 3,
  group: '分发与接口',
  note: '技能与 MCP 导入一次，按平台分发',
  fluid: true,
  hidden: true,
};
