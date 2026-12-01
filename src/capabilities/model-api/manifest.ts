import type { Manifest } from '@/app/router';

// 接口反代：豆包模型接口。它是一条常驻服务（监听端口、鉴权、客户端接入），
// 不是一次性偏好设置，所以在账号中心里单列一个模块，设置页只保留纯配置项。
// hidden：不再占一级导航，入口在账号中心的模块切换里。
export const manifest: Manifest = {
  id: 'model-api',
  title: '接口反代',
  icon: 'model-api',
  order: 5,
  group: '分发与接口',
  note: '豆包模型接口反代：端口、鉴权与客户端接入',
  hidden: true,
  fluid: true,
};
