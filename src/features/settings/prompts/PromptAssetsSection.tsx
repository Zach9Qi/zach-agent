import { useState } from "react";

import { Button } from "@/lib/ui/button";
import { SegmentedControl, type SegmentedOption } from "@/lib/ui/segmented-control";

import { PresetsAndProfileView } from "./PresetsAndProfileView";
import type { PromptAssetsSubTab } from "./prompt-asset-draft";
import { RulesView } from "./RulesView";
import type { PromptAssetsController } from "./use-prompt-assets";

export interface PromptAssetsSectionProps {
  controller?: PromptAssetsController | undefined;
  isDesktop?: boolean;
  subTab?: PromptAssetsSubTab;
  onSubTabChange?: (tab: PromptAssetsSubTab) => void;
  /** 搜索命中特定子视图时透传提示，空表示正常展示 SegmentedControl。 */
  searchMatchHint?: {
    presets: boolean;
    rules: boolean;
  } | null;
}

const PROMPT_ASSETS_SUB_TABS: readonly SegmentedOption<PromptAssetsSubTab>[] = [
  { value: "presets", label: "预设与画像" },
  { value: "rules", label: "规则" },
];

/** 设置页「指令与技能」容器：T-161 挂载「预设与画像」「规则」，为 T-162 预留技能/模板扩展点。 */
export function PromptAssetsSection({
  controller,
  isDesktop = true,
  subTab: controlledSubTab,
  onSubTabChange,
  searchMatchHint = null,
}: PromptAssetsSectionProps) {
  const [internalSubTab, setInternalSubTab] = useState<PromptAssetsSubTab>("presets");
  const subTab = controlledSubTab ?? internalSubTab;
  const setSubTab = onSubTabChange ?? setInternalSubTab;

  if (!isDesktop && !controller?.snapshot) {
    return (
      <div className="rounded-sm border border-hairline bg-surface-canvas px-4 py-4 text-ui text-fg-secondary">
        当前为浏览器预览模式，「指令与技能」资产读取与文件保存仅在桌面应用中可用。
      </div>
    );
  }

  if (!controller) {
    return (
      <div className="rounded-sm border border-hairline bg-surface-canvas px-4 py-4 text-ui text-fg-secondary">
        正在初始化指令与技能模块…
      </div>
    );
  }

  const { snapshot, loading, loadError, refresh } = controller;

  if (!snapshot && loading) {
    return (
      <div className="rounded-sm border border-hairline bg-surface-canvas px-4 py-4 text-ui text-fg-secondary">
        正在读取本地预设、画像与规则配置…
      </div>
    );
  }

  if (!snapshot && loadError) {
    return (
      <div className="space-y-3">
        <div role="alert" className="rounded-sm bg-danger-soft px-4 py-3 text-ui text-danger">
          {loadError.message}
        </div>
        <Button type="button" variant="outline" size="md" onClick={() => void refresh()}>
          重新读取
        </Button>
      </div>
    );
  }

  if (!snapshot) {
    return null;
  }

  const showPresetsInSearch = Boolean(searchMatchHint?.presets);
  const showRulesInSearch = Boolean(searchMatchHint?.rules);
  const isFilteredSearch = Boolean(searchMatchHint && (showPresetsInSearch || showRulesInSearch));

  return (
    <div className="space-y-6">
      {!isFilteredSearch && (
        <div className="flex flex-wrap items-center justify-between gap-3">
          <SegmentedControl
            aria-label="指令与技能视图"
            size="md"
            value={subTab}
            options={PROMPT_ASSETS_SUB_TABS}
            onValueChange={setSubTab}
          />
        </div>
      )}

      {loadError && (
        <div
          role="alert"
          className="flex items-center justify-between gap-3 rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger"
        >
          <span>{loadError.message}</span>
          <Button type="button" variant="outline" size="md" onClick={() => void refresh()}>
            重试
          </Button>
        </div>
      )}

      {isFilteredSearch ? (
        <div className="space-y-6">
          {showPresetsInSearch && <PresetsAndProfileView controller={controller} />}
          {showRulesInSearch && <RulesView controller={controller} />}
        </div>
      ) : subTab === "presets" ? (
        <PresetsAndProfileView controller={controller} />
      ) : (
        <RulesView controller={controller} />
      )}
    </div>
  );
}
