import Eye from "~icons/lucide/eye";
import ShieldAlert from "~icons/lucide/shield-alert";
import ShieldCheck from "~icons/lucide/shield-check";

import type { IconComponent } from "@/lib/icon-types";
import type { ApprovalMode } from "@/types/ipc-common";

export interface ApprovalModeMeta {
  readonly value: ApprovalMode;
  readonly label: string;
  readonly description: string;
  readonly icon: IconComponent;
  readonly iconClassName: string;
  readonly disabled?: boolean;
}

export const APPROVAL_MODE_ORDER: readonly ApprovalMode[] = [
  "read_only",
  "auto_edit",
  "full_auto",
];

export const APPROVAL_MODE_META: Readonly<Record<ApprovalMode, ApprovalModeMeta>> = {
  read_only: {
    value: "read_only",
    label: "仅查看",
    description: "只读探索，禁止修改文件与执行命令",
    icon: Eye,
    iconClassName: "text-fg-secondary",
  },
  auto_edit: {
    value: "auto_edit",
    label: "标准协作",
    description: "工作区内读写自动放行，执行命令与越界访问需确认",
    icon: ShieldCheck,
    iconClassName: "text-accent",
  },
  full_auto: {
    value: "full_auto",
    label: "完全自主",
    description: "工作区内自动执行，越界路径仍需确认",
    icon: ShieldAlert,
    iconClassName: "text-warning",
  },
};

export const APPROVAL_MODE_LIST: readonly ApprovalModeMeta[] = APPROVAL_MODE_ORDER.map(
  (mode) => APPROVAL_MODE_META[mode],
);

/** 按「仅查看 → 标准协作 → 完全自主 → 仅查看」顺序返回下一档权限模式。 */
export function nextApprovalMode(current: ApprovalMode): ApprovalMode {
  const index = APPROVAL_MODE_ORDER.indexOf(current);
  const nextIndex = index === -1 ? 0 : (index + 1) % APPROVAL_MODE_ORDER.length;
  return APPROVAL_MODE_ORDER[nextIndex] ?? "auto_edit";
}

function isHiddenOrInertElement(node: Element): boolean {
  let current: Element | null = node;
  while (current) {
    if (current.hasAttribute("hidden") || current.hasAttribute("inert")) {
      return true;
    }
    current = current.parentElement;
  }
  return false;
}

/** 判定当前前景页面是否存在已开启的非隐藏弹窗或轻浮层。 */
export function hasVisibleOpenDialog(): boolean {
  if (typeof document === "undefined") return false;
  const dialogs = document.querySelectorAll('[role="dialog"], [role="alertdialog"]');
  for (const dialog of dialogs) {
    if (!isHiddenOrInertElement(dialog)) {
      return true;
    }
  }
  return false;
}

export interface ApprovalModeShortcutEvent {
  readonly key: string;
  readonly shiftKey: boolean;
  readonly ctrlKey: boolean;
  readonly metaKey: boolean;
  readonly altKey: boolean;
  readonly repeat?: boolean;
  readonly nativeEvent?: { readonly isComposing?: boolean };
  readonly isComposing?: boolean;
}

/** 判定 `<textarea>` 内的键盘事件是否命中 `Shift+Tab` 模式切换快捷键（排除 IME 合成与组合键）。 */
export function isApprovalModeCycleShortcut(event: ApprovalModeShortcutEvent): boolean {
  const composing = Boolean(event.nativeEvent?.isComposing ?? event.isComposing);
  if (composing || event.repeat) return false;
  return (
    event.key === "Tab" &&
    event.shiftKey &&
    !event.ctrlKey &&
    !event.metaKey &&
    !event.altKey
  );
}
