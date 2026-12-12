// @vitest-environment node
import { describe, expect, it } from "vitest";

import { APPROVAL_MODE_OPTIONS, DEFAULT_APPROVAL_MODE } from "./security-policy-draft";

describe("security-policy-draft 纯函数", () => {
  it("默认新会话审批模式为 auto_edit 并提供三档分段选项", () => {
    expect(DEFAULT_APPROVAL_MODE).toBe("auto_edit");
    expect(APPROVAL_MODE_OPTIONS).toEqual([
      { value: "read_only", label: "仅查看" },
      { value: "auto_edit", label: "标准协作" },
      { value: "full_auto", label: "完全自主" },
    ]);
  });
});
