import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type {
  RevokeWorkspaceTrustInput,
  SaveSecurityPolicyInput,
  SecurityPolicyDto,
  SetWorkspaceContentTrustInput,
} from "@/types/ipc-policy";

import { SecurityPolicySection } from "./SecurityPolicySection";
import { applyMockWorkspaceTrustRevoke, basePolicy } from "./tests/settings-harness.test.helper";

function renderSection(initialPolicy: SecurityPolicyDto) {
  let currentPolicy = initialPolicy;
  const saveCalls: SaveSecurityPolicyInput[] = [];
  const revokeCalls: RevokeWorkspaceTrustInput[] = [];
  const contentTrustCalls: SetWorkspaceContentTrustInput[] = [];
  const deferredTrusts: Array<{
    resolve: () => void;
    reject: (err: unknown) => void;
  }> = [];

  let nextTrustDefer = false;
  let nextTrustReject: string | null = null;

  const propsFor = (policy: SecurityPolicyDto) => ({
    isDesktop: true,
    policy,
    policyLoading: false,
    policyError: null,
    onSavePolicy: vi.fn(async (input: SaveSecurityPolicyInput) => {
      saveCalls.push(input);
      currentPolicy = { ...currentPolicy, ...input };
      rendered.rerender(<SecurityPolicySection {...propsFor(currentPolicy)} />);
    }),
    onRevokeWorkspaceTrust: vi.fn(async (input: RevokeWorkspaceTrustInput) => {
      revokeCalls.push(input);
      currentPolicy = applyMockWorkspaceTrustRevoke(currentPolicy, input);
      rendered.rerender(<SecurityPolicySection {...propsFor(currentPolicy)} />);
      return currentPolicy;
    }),
    onSetWorkspaceContentTrust: vi.fn(async (input: SetWorkspaceContentTrustInput) => {
      contentTrustCalls.push(input);
      if (nextTrustReject !== null) {
        const msg = nextTrustReject;
        nextTrustReject = null;
        throw { code: "STORAGE_ERROR", message: msg, retryable: true };
      }
      const applyUpdate = () => {
        const prev = currentPolicy.workspaceTrust[input.workspaceRoot] ?? {
          commandPrefixes: [],
          extraDirs: [],
          allowedTools: [],
        };
        currentPolicy = {
          ...currentPolicy,
          workspaceTrust: {
            ...currentPolicy.workspaceTrust,
            [input.workspaceRoot]: { ...prev, contentTrust: input.decision },
          },
        };
        rendered.rerender(<SecurityPolicySection {...propsFor(currentPolicy)} />);
        return currentPolicy;
      };
      if (nextTrustDefer) {
        nextTrustDefer = false;
        return new Promise<SecurityPolicyDto>((resolve, reject) => {
          deferredTrusts.push({
            resolve: () => resolve(applyUpdate()),
            reject,
          });
        });
      }
      return applyUpdate();
    }),
  });

  const rendered = render(<SecurityPolicySection {...propsFor(currentPolicy)} />);

  return {
    saveCalls,
    revokeCalls,
    contentTrustCalls,
    deferredTrusts,
    setNextTrustDefer() {
      nextTrustDefer = true;
    },
    setNextTrustReject(message: string) {
      nextTrustReject = message;
    },
    getPolicy: () => currentPolicy,
  };
}

describe("SecurityPolicySection 工作区内容信任管理与回滚", () => {
  it("仅含 contentTrust 的工作区也独立展示，支持切换 trusted/untrusted、单项撤销 content_trust 及清空", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = renderSection({
      ...basePolicy,
      workspaceTrust: {
        "/repo/only-content": {
          commandPrefixes: [],
          extraDirs: [],
          allowedTools: [],
          contentTrust: "trusted",
        },
        "/repo/mixed": {
          commandPrefixes: [],
          extraDirs: [],
          allowedTools: ["mcp_fetch"],
          contentTrust: "untrusted",
        },
      },
    });

    const contentOnlyRegion = screen.getByRole("region", { name: "/repo/only-content" });
    const mixedRegion = screen.getByRole("region", { name: "/repo/mixed" });

    expect(within(contentOnlyRegion).getByText("工作区规则与技能内容信任")).toBeVisible();
    expect(within(contentOnlyRegion).getByText("已信任")).toBeVisible();
    expect(within(mixedRegion).getByText("暂不信任")).toBeVisible();

    // 一键切换 contentTrust，并验证失败时乐观状态回滚与内联 role="alert"。
    harness.setNextTrustDefer();
    await user.click(within(contentOnlyRegion).getByRole("button", { name: "设为暂不信任" }));
    // 乐观切换立即生效。
    expect(within(contentOnlyRegion).getByText("暂不信任")).toBeVisible();

    await act(async () => {
      harness.deferredTrusts[0]?.reject({
        code: "STORAGE_ERROR",
        message: "写入内容信任失败",
        retryable: true,
      });
    });
    expect(await screen.findByRole("alert")).toHaveTextContent("写入内容信任失败");
    // 回滚回已提交的 "已信任"。
    expect(within(contentOnlyRegion).getByText("已信任")).toBeVisible();

    // 成功切换 untrusted -> trusted -> 单项撤销 content_trust。
    await user.click(within(mixedRegion).getByRole("button", { name: "设为已信任" }));
    expect(within(mixedRegion).getByText("已信任")).toBeVisible();
    expect(harness.contentTrustCalls.at(-1)).toEqual({
      workspaceRoot: "/repo/mixed",
      decision: "trusted",
    });

    // mixed 有 allowedTools，撤销 content_trust 后保留条目并重置为“未确认”。
    await user.click(
      within(mixedRegion).getByRole("button", { name: "撤销内容信任 /repo/mixed" }),
    );
    expect(within(mixedRegion).getByText("未确认")).toBeVisible();
    expect(within(mixedRegion).getByText("mcp_fetch")).toBeVisible();

    // only-content 仅含 contentTrust，撤销 content_trust 后整组移除；或直接清空移除。
    await user.click(
      within(contentOnlyRegion).getByRole("button", { name: "撤销内容信任 /repo/only-content" }),
    );
    expect(screen.queryByRole("region", { name: "/repo/only-content" })).toBeNull();

    await user.click(within(mixedRegion).getByRole("button", { name: "清空" }));
    expect(screen.getByText("暂无工作区持久信任")).toBeVisible();
    expect(harness.revokeCalls).toEqual([
      { workspaceKey: "/repo/mixed", target: { kind: "content_trust" } },
      { workspaceKey: "/repo/only-content", target: { kind: "content_trust" } },
      { workspaceKey: "/repo/mixed", target: { kind: "all" } },
    ]);
  });

  it("contentTrust 切换与默认权限模式保存共享串行队列，在途期间不并发且失败不污染后续操作", async () => {
    const user = userEvent.setup({ delay: null });
    const harness = renderSection({
      ...basePolicy,
      workspaceTrust: {
        "/repo/demo": {
          commandPrefixes: [],
          extraDirs: [],
          allowedTools: [],
          contentTrust: "untrusted",
        },
      },
    });

    const demoRegion = screen.getByRole("region", { name: "/repo/demo" });
    const modeGroup = screen.getByRole("radiogroup", { name: "新会话默认权限模式" });

    harness.setNextTrustDefer();
    await user.click(within(demoRegion).getByRole("button", { name: "设为已信任" }));
    expect(harness.contentTrustCalls).toHaveLength(1);
    expect(harness.saveCalls).toHaveLength(0);

    // 在途期间切换默认模式：必须等待 setWorkspaceContentTrust 完成后再发出 saveSecurityPolicy。
    await user.click(within(modeGroup).getByRole("radio", { name: "仅查看" }));
    expect(harness.saveCalls).toHaveLength(0);

    await act(async () => {
      harness.deferredTrusts[0]?.resolve();
    });

    await vi.waitFor(() => {
      expect(harness.saveCalls).toHaveLength(1);
    });
    expect(harness.getPolicy().defaultMode).toBe("read_only");
    expect(harness.getPolicy().workspaceTrust["/repo/demo"]?.contentTrust).toBe("trusted");
  });
});
