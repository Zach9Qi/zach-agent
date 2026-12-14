import type {
  PromptAssetScope,
  PromptLayer,
  PromptSegmentKind,
  SystemPromptBreakdownDto,
} from "@/types/ipc-prompts";

const SEGMENT_TITLES: Record<PromptSegmentKind, string> = {
  static: "L0 静态段",
  session: "L1+L2 会话段",
  dynamic: "L3 动态尾段",
};

const LAYER_LABELS: Record<PromptLayer, string> = {
  core_l0: "L0 通用内核",
  preset_l1: "L1 角色预设",
  profile_l1: "L1 用户画像",
  global_rules_l1: "L1 全局规则",
  workspace_rules_l2: "L2 工作区规则",
  skill_index_l1: "L1 技能索引",
  dynamic_l3: "L3 动态尾注",
};

const SCOPE_LABELS: Record<PromptAssetScope, string> = {
  builtin: "内置",
  global: "全局",
  workspace: "工作区",
  capability_pack: "能力包",
};

export function formatPromptSegmentTitle(kind: PromptSegmentKind): string {
  return SEGMENT_TITLES[kind];
}

export function formatPromptLayerLabel(layer: PromptLayer): string {
  return LAYER_LABELS[layer];
}

export function formatPromptScopeLabel(scope: PromptAssetScope): string {
  return SCOPE_LABELS[scope];
}

export function formatPromptBytes(bytes: number): string {
  const safe = Math.max(0, Math.round(bytes));
  if (safe < 1024) return `${safe} B`;
  const kib = safe / 1024;
  return `${kib < 10 ? kib.toFixed(1) : Math.round(kib)} KiB`;
}

export interface PromptLayerBreakdownItem {
  readonly key: keyof Omit<SystemPromptBreakdownDto, "totalTokens">;
  readonly label: string;
  readonly tokens: number;
}

const BREAKDOWN_ORDER: ReadonlyArray<{
  readonly key: keyof Omit<SystemPromptBreakdownDto, "totalTokens">;
  readonly label: string;
  readonly alwaysShow?: boolean;
}> = [
  { key: "l0CoreTokens", label: "L0 通用内核", alwaysShow: true },
  { key: "presetTokens", label: "L1 角色预设" },
  { key: "profileTokens", label: "L1 用户画像" },
  { key: "globalRulesTokens", label: "L1 全局规则" },
  { key: "workspaceRulesTokens", label: "L2 工作区规则" },
  { key: "skillIndexTokens", label: "L1 技能索引" },
  { key: "dynamicTailTokens", label: "L3 动态尾注", alwaysShow: true },
];

export function buildPromptBreakdownItems(
  breakdown: SystemPromptBreakdownDto,
): PromptLayerBreakdownItem[] {
  const items: PromptLayerBreakdownItem[] = [];
  for (const entry of BREAKDOWN_ORDER) {
    const tokens = Math.max(0, Math.round(breakdown[entry.key]));
    if (tokens > 0 || entry.alwaysShow) {
      items.push({ key: entry.key, label: entry.label, tokens });
    }
  }
  return items;
}
