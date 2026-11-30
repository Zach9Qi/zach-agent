import { AppInfoPanel } from "@/features/app-info/AppInfoPanel";
import { TitleBar } from "@/features/window-chrome/TitleBar";

export function App() {
  return (
    <div className="flex h-screen flex-col bg-surface text-fg">
      <TitleBar />
      <main className="flex flex-1 flex-col items-center justify-center gap-4">
        <h1 className="text-2xl font-semibold tracking-tight">zach-agent</h1>
        <AppInfoPanel />
      </main>
    </div>
  );
}
