import Terminal from "~icons/lucide/terminal";
import type { ComponentType, SVGProps } from "react";
import GitLogo from "~icons/devicon/git";
import PwshLogo from "~icons/devicon/powershell";
import BashLogo from "~icons/logos/bash-icon";
import WindowsPowerShellLogo from "~icons/vscode-icons/file-type-powershell";
import ZshLogo from "~icons/vscode-icons/file-type-zsh";

import { cn } from "@/lib/cn";
import type { TerminalShellKind, TerminalShellPreference } from "@/types/ipc-terminal";

export type TerminalShellIconKind = "auto" | TerminalShellKind;

export interface TerminalShellIconProps {
  shell: TerminalShellIconKind;
  size?: number;
  className?: string;
}

type LogoComponent = ComponentType<SVGProps<SVGSVGElement>>;

// 各受控终端 shell 的官方品牌图标，构建期由 unplugin-icons 从本地 Iconify JSON 集按需内联，运行时不联网：
// PowerShell 7（黑底斜角）与 Windows PowerShell 5.1（蓝底斜角）按真实官方图标区分；
// bash 采用带白底衬的官方六边形标识以保证暗色画布对比度；自动项与通用 /bin/sh 沿用中性 Terminal 线性图标。
const SHELL_LOGOS: Readonly<Record<TerminalShellPreference, LogoComponent>> = {
  pwsh: PwshLogo,
  windowsPowerShell: WindowsPowerShellLogo,
  gitBash: GitLogo,
  bash: BashLogo,
  zsh: ZshLogo,
};

export function TerminalShellIcon({ shell, size = 16, className }: TerminalShellIconProps) {
  if (shell === "auto" || shell === "sh") {
    return (
      <Terminal
        size={size}
        strokeWidth={1.6}
        aria-hidden="true"
        data-terminal-shell-icon={shell}
        className={cn("shrink-0 text-fg-secondary", className)}
      />
    );
  }

  const Logo = SHELL_LOGOS[shell];
  return (
    <Logo
      width={size}
      height={size}
      aria-hidden="true"
      data-terminal-shell-icon={shell}
      className={cn("shrink-0", className)}
    />
  );
}
