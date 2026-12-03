import type { ReactNode } from "react";

import type { ThemePreference } from "@/lib/theme";
import { SettingsGroup, SettingsRow } from "@/lib/ui/settings-group";
import type {
  IpcError,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SaveSecurityPolicyInput,
  SecurityPolicyDto,
  SyncProviderModelsInput,
  SyncProviderModelsResult,
} from "@/types/chat";

import { ProviderProfilesSection } from "./ProviderProfilesSection";
import { SecurityPolicySection } from "./SecurityPolicySection";

export interface SettingsViewProps {
  theme: ThemePreference;
  onThemeChange: (theme: ThemePreference) => void;
  isDesktop: boolean;
  runtimeStatus: RuntimeStatusDto | null;
  runtimeLoading?: boolean;
  runtimeError?: IpcError | null;
  securityPolicy: SecurityPolicyDto | null;
  securityPolicyLoading?: boolean;
  securityPolicyError?: IpcError | null;
  onSaveProfile: (input: SaveProviderProfileInput) => Promise<void>;
  onDeleteProfile: (profileId: string) => Promise<void>;
  onSyncModels: (input: SyncProviderModelsInput) => Promise<SyncProviderModelsResult>;
  onSelectActiveModel: (profileId: string, model: string) => Promise<void>;
  onSaveSecurityPolicy: (input: SaveSecurityPolicyInput) => Promise<void>;
  // 由 src/app/ 经 slot 注入 AppInfoPanel，遵守 features 之间互不依赖的分层约束。
  aboutSlot: ReactNode;
}

const SELECT_CLASS =
  "h-8 rounded-sm border border-border-strong bg-surface-canvas px-2.5 text-ui text-fg focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50";

// 设置视图（patterns.md 第 7 节）：单列分组复用 SettingsGroup / SettingsRow，覆盖外观、多连接配置、持久化安全策略与关于诊断。
export function SettingsView({
  theme,
  onThemeChange,
  isDesktop,
  runtimeStatus,
  runtimeLoading = false,
  runtimeError = null,
  securityPolicy,
  securityPolicyLoading = false,
  securityPolicyError = null,
  onSaveProfile,
  onDeleteProfile,
  onSyncModels,
  onSelectActiveModel,
  onSaveSecurityPolicy,
  aboutSlot,
}: SettingsViewProps) {
  return (
    <section aria-label="设置" className="mx-auto w-full max-w-[640px] space-y-6 px-6 py-8">
      <h1 className="text-title text-fg">设置</h1>

      <SettingsGroup title="外观">
        <SettingsRow
          label="主题外观"
          description="跟随系统时自动匹配操作系统深浅模式，仅将此项保存在本地"
          control={(ids) => (
            <select
              {...ids}
              value={theme}
              onChange={(event) => onThemeChange(event.target.value as ThemePreference)}
              className={SELECT_CLASS}
            >
              <option value="system">跟随系统</option>
              <option value="light">浅色</option>
              <option value="dark">深色</option>
            </select>
          )}
        />
      </SettingsGroup>

      <ProviderProfilesSection
        isDesktop={isDesktop}
        runtimeStatus={runtimeStatus}
        runtimeLoading={runtimeLoading}
        runtimeError={runtimeError}
        onSaveProfile={onSaveProfile}
        onDeleteProfile={onDeleteProfile}
        onSyncModels={onSyncModels}
        onSelectActiveModel={onSelectActiveModel}
      />

      <SecurityPolicySection
        isDesktop={isDesktop}
        policy={securityPolicy}
        policyLoading={securityPolicyLoading}
        policyError={securityPolicyError}
        onSavePolicy={onSaveSecurityPolicy}
      />

      <SettingsGroup title="关于">
        <div className="px-4 py-3">{aboutSlot}</div>
      </SettingsGroup>
    </section>
  );
}
