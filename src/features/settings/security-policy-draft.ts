import type { SegmentedOption } from "@/lib/ui/segmented-control";
import type { ApprovalMode } from "@/types/ipc-common";

export const DEFAULT_APPROVAL_MODE: ApprovalMode = "auto_edit";

export const APPROVAL_MODE_OPTIONS: readonly SegmentedOption<ApprovalMode>[] = [
  { value: "read_only", label: "仅查看" },
  { value: "auto_edit", label: "标准协作" },
  { value: "full_auto", label: "完全自主" },
];
