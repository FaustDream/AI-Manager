import type { Manifest } from '@/app/router';

export const manifest: Manifest = {
  id: 'account-config',
  title: '账号配置',
  icon: 'account-config',
  order: 2.5,
  group: '账号',
  note: '平台配置与运行参数',
  fluid: true,
  // 已并入「账号中心」的「账号配置」子标签，不再占一级导航位；页面组件由那边原样复用。
  hidden: true,
};
