// 悬停光晕的指针坐标：只负责把「鼠标此刻在哪」写进 CSS 变量，动效本身全在 CSS 里。
//
// 为什么需要 JS：CSS 的 :hover 只能表达「进来了」，表达不了「跟到哪儿」。
// 每帧只写两个自定义属性，不触发 React 重渲染，也不新建监听器。

export interface SheenPointer {
  clientX: number;
  clientY: number;
}

/** 相对元素左上角的指针坐标，供 radial-gradient 定位。 */
export function trackSheen(el: HTMLElement, pointer: SheenPointer): void {
  const box = el.getBoundingClientRect();
  el.style.setProperty('--sheen-x', `${Math.round(pointer.clientX - box.left)}px`);
  el.style.setProperty('--sheen-y', `${Math.round(pointer.clientY - box.top)}px`);
}
