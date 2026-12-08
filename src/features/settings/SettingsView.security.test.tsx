import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { SaveSecurityPolicyInput, SecurityPolicyDto } from "@/types/ipc-policy";

import { SettingsView } from "./SettingsView";
import {
  basePolicy,
  baseStatus,
  pasteInto,
  renderSettings,
} from "./tests/settings-harness.test.helper";

describe("SettingsView 安全与权限：分段器即时保存、规则弹窗与并发回滚", () => {
  it("安全与权限支持五工具分段器即时保存、折叠高危基线、弹窗内自定义规则约束（含 Esc 优先关 Select）与紧凑禁用路径 Tag 流", async () => {
    const user = userEvent.setup();
    let currentPolicy: SecurityPolicyDto = { ...basePolicy };
    const savedPolicies: SaveSecurityPolicyInput[] = [];
    const rerenderHolder: { current: (next: SecurityPolicyDto) => void } = {
      current: () => undefined,
    };
    const onSaveSecurityPolicy = vi.fn(async (input: SaveSecurityPolicyInput) => {
      savedPolicies.push(input);
      currentPolicy = { ...currentPolicy, ...input };
      rerenderHolder.current(currentPolicy);
    });

    const rendered = renderSettings({
      initialTab: "security",
      securityPolicy: currentPolicy,
      onSaveSecurityPolicy,
      aboutSlot: null,
    });
    rerenderHolder.current = (next) => {
      rendered.rerender(
        <SettingsView
          theme="system"
          onThemeChange={vi.fn()}
          isDesktop
          platform="windows"
          initialTab="security"
          runtimeStatus={baseStatus}
          securityPolicy={next}
          onSaveProfile={vi.fn().mockResolvedValue(baseStatus)}
          onDeleteProfile={vi.fn().mockResolvedValue(undefined)}
          onSyncModels={vi.fn().mockResolvedValue({ models: [] })}
          onSelectActiveModel={vi.fn().mockResolvedValue(undefined)}
          onSaveSecurityPolicy={onSaveSecurityPolicy}
          aboutSlot={null}
        />,
      );
    };

    // 页面无底部常驻“保存安全策略”按钮。
    expect(screen.queryByRole("button", { name: "保存安全策略" })).toBeNull();

    // 高危终端命令拦截默认收折为单行，点击展开可见拦截范围。
    const baselineToggle = screen.getByRole("button", { name: /高危终端命令拦截/ });
    expect(baselineToggle).toHaveAttribute("aria-expanded", "false");
    await user.click(baselineToggle);
    expect(baselineToggle).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText(/自动拦截根目录递归删除/)).toBeVisible();

    // 切换内置工具权限分段器立即触发自动保存。
    await user.click(
      within(screen.getByRole("radiogroup", { name: "写入文件" })).getByRole("radio", {
        name: "询问",
      }),
    );
    await user.click(
      within(screen.getByRole("radiogroup", { name: "编辑文件" })).getByRole("radio", {
        name: "拒绝",
      }),
    );
    await vi.waitFor(() => {
      expect(savedPolicies).toHaveLength(2);
    });
    expect(savedPolicies[1]?.builtinDefaults).toEqual({
      fileRead: "allow",
      fileList: "allow",
      fileWrite: "ask",
      fileEdit: "deny",
      terminalExec: "allow",
    });

    // 新增自定义规则：打开模态对话框，测 allow 约束与 Esc 优先关闭 Select 不关对话框。
    await user.click(screen.getByRole("button", { name: "添加规则" }));
    const ruleDialog = screen.getByRole("dialog", { name: "添加自定义规则" });

    // 留空“原因说明”直接提交应在弹窗底栏展示 role=alert 校验报错且不关闭弹窗。
    await user.click(within(ruleDialog).getByRole("button", { name: "保存规则" }));
    const ruleValidationAlert = within(ruleDialog).getByRole("alert");
    expect(ruleValidationAlert).toHaveTextContent("规则说明不能为空");
    expect(screen.getByRole("dialog", { name: "添加自定义规则" })).toBeInTheDocument();

    await user.click(
      within(within(ruleDialog).getByRole("radiogroup", { name: "策略动作" })).getByRole("radio", {
        name: "允许",
      }),
    );

    // 验证 Esc 优先关闭目标工具下拉而不是关闭规则对话框。
    await user.click(within(ruleDialog).getByRole("combobox", { name: "目标工具" }));
    expect(within(screen.getByRole("listbox")).queryByRole("option", { name: "全部工具" })).toBeNull();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(screen.getByRole("dialog", { name: "添加自定义规则" })).toBeInTheDocument();

    await user.click(within(ruleDialog).getByRole("combobox", { name: "目标工具" }));
    await user.click(within(screen.getByRole("listbox")).getByRole("option", { name: "终端命令" }));

    // 允许规则的作用范围分段器不包含“工作区外”。
    const boundaryGroup = within(ruleDialog).getByRole("radiogroup", { name: "作用范围" });
    expect(within(boundaryGroup).queryByRole("radio", { name: "工作区外" })).toBeNull();

    expect(within(ruleDialog).getByLabelText("命令模式")).toBeVisible();
    await pasteInto(user, within(ruleDialog).getByLabelText("命令模式"), "cargo test*");
    await user.type(within(ruleDialog).getByLabelText("原因说明"), "允许运行本地测试{enter}");
    await vi.waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    expect(screen.getByText(/允许运行本地测试/)).toBeInTheDocument();

    // 禁止访问的路径紧凑 Tag 流：新增一条、移除一条、再点击“恢复默认”回到 9 条，每步自动保存。
    const deniedInput = screen.getByLabelText("新增禁止访问路径");
    await pasteInto(user, deniedInput, "**/*.secret");
    await user.click(screen.getByRole("button", { name: "添加" }));
    const deniedList = screen.getByRole("list", { name: "禁止访问路径列表" });
    expect(within(deniedList).getByText("**/*.secret")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "移除禁用路径 **/*.pem" }));
    expect(within(deniedList).queryByText("**/*.pem")).toBeNull();

    await user.click(screen.getByRole("button", { name: "恢复默认" }));
    expect(within(deniedList).getAllByRole("listitem")).toHaveLength(9);

    const latestSaved = savedPolicies.at(-1);
    expect(latestSaved?.customRules).toHaveLength(2);
    expect(latestSaved?.deniedPathPatterns).toHaveLength(9);
    expect("enableHighRiskCommandBaseline" in (latestSaved ?? {})).toBe(false);
    expect(screen.queryByText("已保存")).toBeNull();
    expect(screen.queryByText("保存中…")).toBeNull();
  });

  it("自定义规则弹窗支持取消丢弃草稿、删除靠前规则后编辑后续规则且不覆写错位，且快速连点按最新快照串行落盘", async () => {
    const user = userEvent.setup();
    const savedPolicies: SaveSecurityPolicyInput[] = [];
    let currentPolicy: SecurityPolicyDto = {
      ...basePolicy,
      customRules: [
        {
          id: "rule-0",
          effect: "deny",
          toolName: "file_write",
          workspaceBoundary: "inside_workspace",
          pathPattern: "locked/**",
          reason: "禁止修改 locked",
        },
        {
          id: "rule-1",
          effect: "ask",
          riskLevel: "medium",
          toolName: "file_edit",
          workspaceBoundary: "inside_workspace",
          pathPattern: "docs/**",
          reason: "修改文档前确认",
        },
        {
          id: "rule-2",
          effect: "allow",
          toolName: "terminal_exec",
          workspaceBoundary: "any",
          commandPattern: "git status*",
          reason: "允许 git status",
        },
      ],
    };

    const holdFirst: { resolve: (() => void) | null } = { resolve: null };
    let holdNextCall = false;
    const rerenderHolder: { current: (next: SecurityPolicyDto) => void } = {
      current: () => undefined,
    };
    const onSaveSecurityPolicy = vi.fn(async (input: SaveSecurityPolicyInput) => {
      savedPolicies.push(input);
      if (holdNextCall) {
        holdNextCall = false;
        await new Promise<void>((resolve) => {
          holdFirst.resolve = resolve;
        });
      }
      currentPolicy = { ...currentPolicy, ...input };
      rerenderHolder.current(currentPolicy);
    });

    const rendered = renderSettings({
      initialTab: "security",
      securityPolicy: currentPolicy,
      onSaveSecurityPolicy,
      aboutSlot: null,
    });
    rerenderHolder.current = (next) => {
      rendered.rerender(
        <SettingsView
          theme="system"
          onThemeChange={vi.fn()}
          isDesktop
          platform="windows"
          initialTab="security"
          runtimeStatus={baseStatus}
          securityPolicy={next}
          onSaveProfile={vi.fn().mockResolvedValue(baseStatus)}
          onDeleteProfile={vi.fn().mockResolvedValue(undefined)}
          onSyncModels={vi.fn().mockResolvedValue({ models: [] })}
          onSelectActiveModel={vi.fn().mockResolvedValue(undefined)}
          onSaveSecurityPolicy={onSaveSecurityPolicy}
          aboutSlot={null}
        />,
      );
    };

    // 先打开编辑 rule-1 修改说明后取消，原规则说明保持不变且不触发保存。
    await user.click(screen.getByRole("button", { name: "编辑规则 rule-1" }));
    const canceledDialog = screen.getByRole("dialog", { name: "编辑规则：rule-1" });
    await user.clear(within(canceledDialog).getByLabelText("原因说明"));
    await pasteInto(user, within(canceledDialog).getByLabelText("原因说明"), "未保存的草稿");
    await user.click(within(canceledDialog).getByRole("button", { name: "取消" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByText(/修改文档前确认/)).toBeInTheDocument();
    expect(savedPolicies).toHaveLength(0);

    // 删除第 1 条规则（rule-0）后再编辑 rule-1 并保存，顺序与内容无错位。
    await user.click(screen.getByRole("button", { name: "删除规则 rule-0" }));
    await vi.waitFor(() => {
      expect(savedPolicies).toHaveLength(1);
    });
    await user.click(screen.getByRole("button", { name: "编辑规则 rule-1" }));
    const editDialog = screen.getByRole("dialog", { name: "编辑规则：rule-1" });
    const reasonInput = within(editDialog).getByLabelText("原因说明");
    await user.clear(reasonInput);
    await pasteInto(user, reasonInput, "修改文档前必须二次确认");
    await user.click(within(editDialog).getByRole("button", { name: "保存规则" }));
    await vi.waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    expect(savedPolicies.at(-1)?.customRules.map((r) => [r.id, r.reason])).toEqual([
      ["rule-1", "修改文档前必须二次确认"],
      ["rule-2", "允许 git status"],
    ]);

    // 快速连续切换两项工具权限：第 1 次请求挂起期间不并发重入，放行后自动补发最新合并快照。
    const countBeforeBurst = savedPolicies.length;
    holdNextCall = true;
    await user.click(
      within(screen.getByRole("radiogroup", { name: "写入文件" })).getByRole("radio", {
        name: "询问",
      }),
    );
    await user.click(
      within(screen.getByRole("radiogroup", { name: "编辑文件" })).getByRole("radio", {
        name: "拒绝",
      }),
    );
    expect(savedPolicies).toHaveLength(countBeforeBurst + 1);
    holdFirst.resolve?.();
    await vi.waitFor(() => {
      expect(savedPolicies).toHaveLength(countBeforeBurst + 2);
    });
    expect(savedPolicies.at(-1)?.builtinDefaults).toMatchObject({
      fileWrite: "ask",
      fileEdit: "deny",
    });
  });

  it("安全策略删除规则在途禁用编辑防错位、弹窗保存失败留窗报错可重试、连点部分失败回滚至最近持久化快照且不展示多余已保存小字", async () => {
    const user = userEvent.setup();
    let currentPolicy: SecurityPolicyDto = {
      ...basePolicy,
      customRules: [
        {
          id: "rule-0",
          effect: "deny",
          toolName: "file_write",
          workspaceBoundary: "outside_workspace",
          reason: "禁止越界写入",
        },
        {
          id: "rule-1",
          effect: "ask",
          riskLevel: "medium",
          toolName: "file_edit",
          workspaceBoundary: "inside_workspace",
          reason: "编辑前确认",
        },
      ],
    };

    const rerenderHolder: { current: (next: SecurityPolicyDto) => void } = {
      current: () => undefined,
    };
    const pendingGate: {
      mode: "resolve" | "reject-next" | "hold-reject" | "hold-resolve";
      release: (() => void) | null;
      rejectNext: boolean;
    } = { mode: "resolve", release: null, rejectNext: false };

    const savedPayloads: SaveSecurityPolicyInput[] = [];
    const onSaveSecurityPolicy = vi.fn(async (input: SaveSecurityPolicyInput) => {
      savedPayloads.push(input);
      if (pendingGate.mode === "hold-reject") {
        pendingGate.mode = "resolve";
        await new Promise<void>((resolve) => {
          pendingGate.release = resolve;
        });
        throw { code: "INTERNAL_ERROR", message: "删除规则写入失败", retryable: true };
      }
      if (pendingGate.mode === "hold-resolve") {
        pendingGate.mode = "resolve";
        await new Promise<void>((resolve) => {
          pendingGate.release = resolve;
        });
        currentPolicy = { ...currentPolicy, ...input };
        rerenderHolder.current(currentPolicy);
        return;
      }
      if (pendingGate.rejectNext) {
        pendingGate.rejectNext = false;
        throw { code: "INTERNAL_ERROR", message: "持久化落盘失败", retryable: true };
      }
      currentPolicy = { ...currentPolicy, ...input };
      rerenderHolder.current(currentPolicy);
    });

    const rendered = renderSettings({
      initialTab: "security",
      securityPolicy: currentPolicy,
      onSaveSecurityPolicy,
      aboutSlot: null,
    });
    rerenderHolder.current = (next) => {
      rendered.rerender(
        <SettingsView
          theme="system"
          onThemeChange={vi.fn()}
          isDesktop
          platform="windows"
          initialTab="security"
          runtimeStatus={baseStatus}
          securityPolicy={next}
          onSaveProfile={vi.fn().mockResolvedValue(baseStatus)}
          onDeleteProfile={vi.fn().mockResolvedValue(undefined)}
          onSyncModels={vi.fn().mockResolvedValue({ models: [] })}
          onSelectActiveModel={vi.fn().mockResolvedValue(undefined)}
          onSaveSecurityPolicy={onSaveSecurityPolicy}
          aboutSlot={null}
        />,
      );
    };

    // 1) 删除 rule-0 在途期间禁用所有规则的添加/编辑/删除按钮，杜绝回滚后索引错位覆盖；失败后完整回滚 [rule-0, rule-1]。
    pendingGate.mode = "hold-reject";
    await user.click(screen.getByRole("button", { name: "删除规则 rule-0" }));
    expect(screen.getByRole("button", { name: "添加规则" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "编辑规则 rule-1" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "删除规则 rule-1" })).toBeDisabled();

    pendingGate.release?.();
    await vi.waitFor(() => {
      expect(screen.getByRole("alert")).toHaveTextContent("删除规则写入失败");
    });
    expect(screen.getByText("rule-0")).toBeInTheDocument();
    expect(screen.getByText("rule-1")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "编辑规则 rule-1" })).toBeEnabled();

    // 2) 回滚后编辑 rule-1：首次提交失败保持弹窗打开并展示弹窗内 alert，重试成功后仅更新 rule-1 不覆盖 rule-0。
    await user.click(screen.getByRole("button", { name: "编辑规则 rule-1" }));
    const editDialog = screen.getByRole("dialog", { name: "编辑规则：rule-1" });
    const reasonInput = within(editDialog).getByLabelText("原因说明");
    await user.clear(reasonInput);
    await pasteInto(user, reasonInput, "更新后的确认理由");

    pendingGate.rejectNext = true;
    await user.click(within(editDialog).getByRole("button", { name: "保存规则" }));
    await vi.waitFor(() => {
      expect(within(editDialog).getByRole("alert")).toHaveTextContent("持久化落盘失败");
    });
    expect(screen.getByRole("dialog", { name: "编辑规则：rule-1" })).toBeInTheDocument();

    await user.click(within(editDialog).getByRole("button", { name: "保存规则" }));
    await vi.waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    expect(currentPolicy.customRules.map((r) => [r.id, r.reason])).toEqual([
      ["rule-0", "禁止越界写入"],
      ["rule-1", "更新后的确认理由"],
    ]);

    // 3) 连续连点两项工具权限：第 1 次成功、第 2 次失败 -> 回滚至第 1 次已持久化快照（fileWrite=ask, fileEdit=allow）。
    pendingGate.mode = "hold-resolve";
    pendingGate.rejectNext = true;
    await user.click(
      within(screen.getByRole("radiogroup", { name: "写入文件" })).getByRole("radio", {
        name: "询问",
      }),
    );
    await user.click(
      within(screen.getByRole("radiogroup", { name: "编辑文件" })).getByRole("radio", {
        name: "拒绝",
      }),
    );
    pendingGate.release?.();
    await vi.waitFor(() => {
      expect(screen.getByRole("alert")).toHaveTextContent("持久化落盘失败");
    });
    expect(
      within(screen.getByRole("radiogroup", { name: "写入文件" })).getByRole("radio", {
        name: "询问",
      }),
    ).toHaveAttribute("aria-checked", "true");
    expect(
      within(screen.getByRole("radiogroup", { name: "编辑文件" })).getByRole("radio", {
        name: "允许",
      }),
    ).toHaveAttribute("aria-checked", "true");

    // 4) 禁用路径新增失败回滚；切入搜索仅命中“禁止访问的路径”时新增成功即时落盘且不展示多余“已保存”小字。
    pendingGate.rejectNext = true;
    const pathInput = screen.getByLabelText("新增禁止访问路径");
    await pasteInto(user, pathInput, "**/*.bad");
    await user.click(screen.getByRole("button", { name: "添加" }));
    await vi.waitFor(() => {
      expect(screen.getByRole("alert")).toHaveTextContent("持久化落盘失败");
    });
    expect(screen.getByRole("list", { name: "禁止访问路径列表" })).not.toHaveTextContent(
      "**/*.bad",
    );

    await pasteInto(user, screen.getByRole("searchbox", { name: "搜索设置" }), "禁止访问的路径");
    expect(screen.queryByRole("radiogroup", { name: "读取文件" })).toBeNull();
    await pasteInto(user, screen.getByLabelText("新增禁止访问路径"), "**/*.ok");
    await user.click(screen.getByRole("button", { name: "添加" }));
    await vi.waitFor(() => {
      expect(savedPayloads.at(-1)?.deniedPathPatterns).toContain("**/*.ok");
    });
    expect(screen.getByRole("list", { name: "禁止访问路径列表" })).toHaveTextContent("**/*.ok");
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByText("已保存")).toBeNull();
  });
});
