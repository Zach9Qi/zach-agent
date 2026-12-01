import { lazy, Suspense } from "react";

import { AppInfoPanel } from "@/features/app-info/AppInfoPanel";
import { TitleBar } from "@/features/window-chrome/TitleBar";

// 生产构建里 import.meta.env.DEV 被替换成 false，整个三元连同动态 import 一起作为死代码删除，
// 样板页不会进 dist。静态 import 能否被摇树取决于模块副作用判断，不可靠（T-006 设计要点）。
const DesignSpecimen = import.meta.env.DEV
  ? lazy(() => import("@/features/design-specimen/DesignSpecimen").then((m) => ({ default: m.DesignSpecimen })))
  : null;

function specimenRequested(): boolean {
  return new URLSearchParams(window.location.search).get("specimen") === "1";
}

export function App() {
  if (DesignSpecimen && specimenRequested()) {
    return (
      <Suspense fallback={null}>
        <DesignSpecimen />
      </Suspense>
    );
  }

  return (
    <div className="flex h-screen flex-col bg-surface-canvas text-fg">
      <TitleBar />
      <main className="flex flex-1 flex-col items-center justify-center gap-4">
        <h1 className="text-title">zach-agent</h1>
        <AppInfoPanel />
      </main>
    </div>
  );
}
