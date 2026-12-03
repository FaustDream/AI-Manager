import type { Manifest } from '@/app/router';

// 接口反代：豆包模型接口。它是一条常驻服务（监听端口、鉴权、客户端接入），
// 不是一次性偏好设置，所以作为独立能力页存在，设置页只保留纯配置项。
export const manifest: Manifest = {
  id: 'model-api',
  title: '接口反代',
  icon: 'model-api',
  order: 5,
  group: '账号',
  note: '豆包模型接口反代：端口、鉴权与客户端接入',
  fluid: true,
  // 不占一级导航格子：入口在「设置 → 维护」，避免把账号组挤成六个图标
  hidden: true,
};
