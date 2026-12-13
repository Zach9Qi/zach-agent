import { createContext, useContext } from "react";

// 时间轴可展开行把自身展开态下发给详情子树：收折时详情仍挂在 DOM 里以便过渡动画，
// 需要按需拉取数据的子视图（如工具附件图预览）据此延迟到首次展开才发起 IPC。
// 默认 true：脱离时间轴单独渲染详情时保持立即加载。
const DetailOpenContext = createContext(true);

export const DetailOpenProvider = DetailOpenContext.Provider;

export function useDetailOpen(): boolean {
  return useContext(DetailOpenContext);
}
