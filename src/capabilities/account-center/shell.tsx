// 账号中心的壳层桥：与页面生命周期无关、要在任意页面都接住的界面挂这里
// （由全局 Provider 按目录扫描挂载，见 src/app/providers.tsx）。
export { ZcodeCaptchaBridge as default } from './zcode/ZcodeCaptchaBridge';
