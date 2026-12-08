import type { Manifest } from '@/app/router';

export const manifest: Manifest = {
  id: 'downloader',
  title: '媒体下载',
  icon: 'downloader',
  // 排在资料库（9）之后、设置（10）之前，同属「资产」组的最后一站。
  order: 9.5,
  group: '资产',
  note: '解析视频链接，按格式下载合流画面、纯画面、纯音频与封面',
  fluid: true,
};
