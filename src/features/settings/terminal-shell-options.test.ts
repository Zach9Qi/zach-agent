// @vitest-environment node
import { describe, expect, it } from "vitest";

import type { TerminalShellOptionDto, TerminalShellsDto } from "@/types/ipc-terminal";

import {
  AUTO_TERMINAL_SHELL_VALUE,
  buildTerminalShellSelectOptions,
  deriveTerminalShellNotice,
  fromTerminalShellSelectValue,
  resolveTerminalShellSelectValue,
} from "./terminal-shell-options";

const PWSH_OPT: TerminalShellOptionDto = {
  id: "pwsh",
  label: "PowerShell 7",
  syntax: "powerShell",
  available: true,
  path: "C:\\Program Files\\PowerShell\\7\\pwsh.exe",
};

const PS51_OPT: TerminalShellOptionDto = {
  id: "windowsPowerShell",
  label: "Windows PowerShell 5.1",
  syntax: "powerShell",
  available: true,
  path: "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
};

const GIT_BASH_UNAVAILABLE_OPT: TerminalShellOptionDto = {
  id: "gitBash",
  label: "Git Bash",
  syntax: "posix",
  available: false,
  path: null,
};

const UNIX_SH_OPT: TerminalShellOptionDto = {
  id: "sh",
  label: "/bin/sh",
  syntax: "posix",
  available: true,
  path: "/bin/sh",
};

const UNIX_BASH_OPT: TerminalShellOptionDto = {
  id: "bash",
  label: "bash",
  syntax: "posix",
  available: true,
  path: "/bin/bash",
};

const UNIX_ZSH_OPT: TerminalShellOptionDto = {
  id: "zsh",
  label: "zsh",
  syntax: "posix",
  available: false,
  path: null,
};

describe("terminal-shell-options 选项与提示推导", () => {
  it("选择值与偏好值双向转换，不可用或不在当前平台候选表的偏好回退为自动", () => {
    expect(fromTerminalShellSelectValue(AUTO_TERMINAL_SHELL_VALUE)).toBeNull();
    expect(fromTerminalShellSelectValue("windowsPowerShell")).toBe("windowsPowerShell");

    expect(resolveTerminalShellSelectValue(null)).toBe(AUTO_TERMINAL_SHELL_VALUE);
    expect(
      resolveTerminalShellSelectValue({
        selected: "windowsPowerShell",
        effective: PS51_OPT,
        selectedUnavailable: false,
        options: [PWSH_OPT, PS51_OPT, GIT_BASH_UNAVAILABLE_OPT],
      }),
    ).toBe("windowsPowerShell");
    expect(
      resolveTerminalShellSelectValue({
        selected: "gitBash",
        effective: PWSH_OPT,
        selectedUnavailable: true,
        options: [PWSH_OPT, PS51_OPT, GIT_BASH_UNAVAILABLE_OPT],
      }),
    ).toBe(AUTO_TERMINAL_SHELL_VALUE);
    expect(
      resolveTerminalShellSelectValue({
        selected: "pwsh",
        effective: UNIX_SH_OPT,
        selectedUnavailable: false,
        options: [UNIX_BASH_OPT, UNIX_ZSH_OPT],
      }),
    ).toBe(AUTO_TERMINAL_SHELL_VALUE);
  });

  it("自动项文本包含当前生效 shell，未检测到的候选直接隐藏不生成禁用项", () => {
    const shells: TerminalShellsDto = {
      selected: null,
      effective: PWSH_OPT,
      selectedUnavailable: false,
      options: [PWSH_OPT, PS51_OPT, GIT_BASH_UNAVAILABLE_OPT],
    };

    expect(buildTerminalShellSelectOptions(shells)).toEqual([
      { value: "auto", label: "自动（PowerShell 7）" },
      { value: "pwsh", label: "PowerShell 7" },
      { value: "windowsPowerShell", label: "Windows PowerShell 5.1" },
    ]);

    // 显式选中可用 shell 时，effective 即当前显式项而非自动解析结果，“自动”项不误标显式项名称。
    const explicit: TerminalShellsDto = {
      selected: "windowsPowerShell",
      effective: PS51_OPT,
      selectedUnavailable: false,
      options: [PWSH_OPT, PS51_OPT, GIT_BASH_UNAVAILABLE_OPT],
    };
    expect(buildTerminalShellSelectOptions(explicit)[0]).toEqual({
      value: "auto",
      label: "自动",
    });
  });

  it("数据为空、无可用 shell 或跨平台失效偏好时仅保留自动与当前平台可用候选", () => {
    expect(buildTerminalShellSelectOptions(null)).toEqual([{ value: "auto", label: "自动" }]);

    const noEffective: TerminalShellsDto = {
      selected: null,
      effective: null,
      selectedUnavailable: false,
      options: [{ ...PWSH_OPT, available: false, path: null }],
    };
    expect(buildTerminalShellSelectOptions(noEffective)).toEqual([
      { value: "auto", label: "自动" },
    ]);

    const crossPlatform: TerminalShellsDto = {
      selected: "pwsh",
      effective: UNIX_SH_OPT,
      selectedUnavailable: true,
      options: [UNIX_BASH_OPT, UNIX_ZSH_OPT],
    };
    expect(buildTerminalShellSelectOptions(crossPlatform)).toEqual([
      { value: "auto", label: "自动（/bin/sh）" },
      { value: "bash", label: "bash" },
    ]);

    // 防御性边界：即使上游未标 selectedUnavailable，越界偏好回退“自动”时自动项也应一致展示生效 shell。
    expect(
      buildTerminalShellSelectOptions({
        ...crossPlatform,
        selectedUnavailable: false,
      })[0],
    ).toEqual({ value: "auto", label: "自动（/bin/sh）" });
  });

  it("按 selectedUnavailable 与 effective 推导回退提示和不可用提示", () => {
    expect(deriveTerminalShellNotice(null)).toBeNull();

    const normal: TerminalShellsDto = {
      selected: null,
      effective: PWSH_OPT,
      selectedUnavailable: false,
      options: [PWSH_OPT, PS51_OPT, GIT_BASH_UNAVAILABLE_OPT],
    };
    expect(deriveTerminalShellNotice(normal)).toBeNull();

    const fallback: TerminalShellsDto = {
      selected: "gitBash",
      effective: PWSH_OPT,
      selectedUnavailable: true,
      options: [PWSH_OPT, PS51_OPT, GIT_BASH_UNAVAILABLE_OPT],
    };
    const fallbackNotice = deriveTerminalShellNotice(fallback);
    expect(fallbackNotice?.kind).toBe("fallback");
    expect(fallbackNotice?.message).toContain("Git Bash");
    expect(fallbackNotice?.message).toContain("PowerShell 7");

    const crossPlatformFallback: TerminalShellsDto = {
      selected: "pwsh",
      effective: UNIX_SH_OPT,
      selectedUnavailable: true,
      options: [UNIX_BASH_OPT, UNIX_ZSH_OPT],
    };
    const crossNotice = deriveTerminalShellNotice(crossPlatformFallback);
    expect(crossNotice?.kind).toBe("fallback");
    expect(crossNotice?.message).toContain("PowerShell 7");
    expect(crossNotice?.message).toContain("/bin/sh");

    const noneAvailable: TerminalShellsDto = {
      selected: null,
      effective: null,
      selectedUnavailable: false,
      options: [
        { ...PWSH_OPT, available: false, path: null },
        { ...PS51_OPT, available: false, path: null },
        GIT_BASH_UNAVAILABLE_OPT,
      ],
    };
    const noneNotice = deriveTerminalShellNotice(noneAvailable);
    expect(noneNotice?.kind).toBe("unavailable");
    expect(noneNotice?.message).toContain("不可用");

    const selectedGoneAndNoneAvailable: TerminalShellsDto = {
      selected: "gitBash",
      effective: null,
      selectedUnavailable: true,
      options: [
        { ...PWSH_OPT, available: false, path: null },
        { ...PS51_OPT, available: false, path: null },
        GIT_BASH_UNAVAILABLE_OPT,
      ],
    };
    const bothNotice = deriveTerminalShellNotice(selectedGoneAndNoneAvailable);
    expect(bothNotice?.kind).toBe("unavailable");
    expect(bothNotice?.message).toContain("Git Bash");
    expect(bothNotice?.message).toContain("不可用");
  });
});
