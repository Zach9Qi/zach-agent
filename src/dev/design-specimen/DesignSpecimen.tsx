import { useState } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";

import { Scales } from "./Scales";
import { SettingsPanel } from "./SettingsPanel";
import { Workbench } from "./Workbench";

type ThemeChoice = "light" | "dark" | "system";

const CHOICES: { value: ThemeChoice; label: string }[] = [
  { value: "light", label: "浅色" },
  { value: "dark", label: "深色" },
  { value: "system", label: "跟随系统" },
];

// 主题机制见 docs/design/tokens.md 第 1 节：跟随系统就是不设 data-theme，交给 prefers-color-scheme。
function readTheme(): ThemeChoice {
  const theme = document.documentElement.dataset.theme;
  return theme === "light" || theme === "dark" ? theme : "system";
}

function applyTheme(choice: ThemeChoice) {
  const root = document.documentElement;
  if (choice === "system") delete root.dataset.theme;
  else root.dataset.theme = choice;
}

function ThemeBar() {
  const [theme, setTheme] = useState(readTheme);

  return (
    <div className="flex h-11 items-center justify-between px-4">
      <p className="text-ui font-medium text-fg">视觉样板（仅开发态）</p>
      <div role="group" aria-label="主题" className="flex gap-1">
        {CHOICES.map((choice) => (
          <Button
            key={choice.value}
            size="sm"
            aria-pressed={theme === choice.value}
            className={cn("px-3", theme === choice.value && "bg-fill-selected text-fg hover:bg-fill-selected")}
            onClick={() => {
              applyTheme(choice.value);
              setTheme(choice.value);
            }}
          >
            {choice.label}
          </Button>
        ))}
      </div>
    </div>
  );
}

// 开发态视觉样板页（T-006），只由 src/app/App.tsx 在 DEV 且 ?specimen=1 时懒加载。
// data-design-specimen 供生产构建产物检查使用：dist 里出现它就说明样板页被打进了包。
export function DesignSpecimen() {
  return (
    <div data-design-specimen className="min-h-screen bg-surface-canvas text-fg">
      <ThemeBar />
      <Workbench />
      <SettingsPanel />
      <Scales />
    </div>
  );
}
