import { useState, type FormEvent, type ReactNode } from "react";

import type { ThemePreference } from "@/lib/theme";
import { Button } from "@/lib/ui/button";
import { SettingsGroup, SettingsRow } from "@/lib/ui/settings-group";
import { normalizeIpcError } from "@/services/chat";
import type { AuthMode, IpcError, RuntimeStatusDto, SaveConnectionConfigInput } from "@/types/chat";

export interface SettingsViewProps {
  theme: ThemePreference;
  onThemeChange: (theme: ThemePreference) => void;
  isDesktop: boolean;
  runtimeStatus: RuntimeStatusDto | null;
  runtimeLoading?: boolean;
  runtimeError?: IpcError | null;
  onSaveConfig: (input: SaveConnectionConfigInput) => Promise<void>;
  // 由 src/app/ 经 slot 注入 AppInfoPanel，遵守 features 之间互不依赖的分层约束。
  aboutSlot: ReactNode;
}

const DEFAULT_MODEL = "claude-sonnet-4-5";
const DEFAULT_BASE_URL = "https://api.anthropic.com";

const FIELD_CLASS =
  "h-8 w-60 rounded-sm border border-border-strong bg-surface-canvas px-2.5 text-ui text-fg placeholder:text-fg-tertiary focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50";

const SELECT_CLASS =
  "h-8 rounded-sm border border-border-strong bg-surface-canvas px-2.5 text-ui text-fg focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50";

// 最小设置视图（patterns.md 第 7 节）：复用 SettingsGroup / SettingsRow，覆盖外观、Anthropic 模型与钥匙串、关于诊断。
export function SettingsView({
  theme,
  onThemeChange,
  isDesktop,
  runtimeStatus,
  runtimeLoading = false,
  runtimeError = null,
  onSaveConfig,
  aboutSlot,
}: SettingsViewProps) {
  const [modelDraft, setModelDraft] = useState<string | null>(null);
  const [baseUrlDraft, setBaseUrlDraft] = useState<string | null>(null);
  const [authModeDraft, setAuthModeDraft] = useState<AuthMode | null>(null);
  const [apiKeyInput, setApiKeyInput] = useState("");
  const [saving, setSaving] = useState(false);
  const [clearing, setClearing] = useState(false);
  const [saveError, setSaveError] = useState<IpcError | null>(null);
  const [feedback, setFeedback] = useState<string | null>(null);

  const model = modelDraft ?? runtimeStatus?.model ?? DEFAULT_MODEL;
  const baseUrl = baseUrlDraft ?? runtimeStatus?.baseUrl ?? DEFAULT_BASE_URL;
  const authMode = authModeDraft ?? runtimeStatus?.authMode ?? "api_key";

  const busy = saving || clearing;
  // 仅当真实运行时状态已加载后才开放配置编辑与保存，避免在加载中或失败时用默认值覆写既有 connection.json。
  const configReady = isDesktop && runtimeStatus !== null;
  const apiKeyConfigured = runtimeStatus?.apiKeyConfigured ?? false;

  const keychainDescription = !isDesktop
    ? "浏览器预览模式未连接系统钥匙串"
    : runtimeError && runtimeStatus === null
      ? "无法读取运行时状态，暂不可访问系统钥匙串"
      : runtimeLoading || runtimeStatus === null
        ? "正在读取系统钥匙串状态"
        : apiKeyConfigured
          ? "已存入系统钥匙串"
          : "尚未配置密钥";

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!configReady || busy) return;

    setSaving(true);
    setSaveError(null);
    setFeedback(null);

    const payload: SaveConnectionConfigInput = {
      model: model.trim(),
      baseUrl: baseUrl.trim(),
      authMode,
      // 留空时不传 apiKey 键，保留既有系统钥匙串密钥（ADR-0010 第 2 节）。
      ...(apiKeyInput !== "" ? { apiKey: apiKeyInput } : {}),
    };

    try {
      await onSaveConfig(payload);
      // 保存成功后立即清空密码输入框并同步回服务端规范值，避免密钥滞留前端状态。
      setModelDraft(null);
      setBaseUrlDraft(null);
      setAuthModeDraft(null);
      setApiKeyInput("");
      setFeedback("配置已保存");
    } catch (error) {
      setSaveError(normalizeIpcError(error));
    } finally {
      setSaving(false);
    }
  }

  async function handleClearApiKey() {
    if (!configReady || busy || !apiKeyConfigured) return;

    setClearing(true);
    setSaveError(null);
    setFeedback(null);

    const payload: SaveConnectionConfigInput = {
      model: (runtimeStatus?.model ?? model).trim(),
      baseUrl: (runtimeStatus?.baseUrl ?? baseUrl).trim(),
      authMode: runtimeStatus?.authMode ?? authMode,
      clearApiKey: true,
    };

    try {
      await onSaveConfig(payload);
      setApiKeyInput("");
      setFeedback("已清除系统钥匙串中的密钥");
    } catch (error) {
      setSaveError(normalizeIpcError(error));
    } finally {
      setClearing(false);
    }
  }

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

      <form noValidate onSubmit={handleSubmit} className="space-y-3">
        <SettingsGroup title="模型与凭据（Anthropic）">
          <SettingsRow
            label="模型名称"
            description="用于 Anthropic Messages 请求的模型标识"
            control={(ids) => (
              <input
                {...ids}
                type="text"
                value={model}
                disabled={!configReady || busy}
                onChange={(event) => {
                  setModelDraft(event.target.value);
                  setFeedback(null);
                }}
                placeholder={DEFAULT_MODEL}
                className={FIELD_CLASS}
              />
            )}
          />
          <SettingsRow
            label="Base URL"
            description="仅允许 http 或 https 网关地址，不支持内嵌凭据"
            control={(ids) => (
              <input
                {...ids}
                type="text"
                value={baseUrl}
                disabled={!configReady || busy}
                onChange={(event) => {
                  setBaseUrlDraft(event.target.value);
                  setFeedback(null);
                }}
                placeholder={DEFAULT_BASE_URL}
                className={FIELD_CLASS}
              />
            )}
          />
          <SettingsRow
            label="认证模式"
            description="选择上游 API 密钥请求头格式"
            control={(ids) => (
              <select
                {...ids}
                value={authMode}
                disabled={!configReady || busy}
                onChange={(event) => {
                  setAuthModeDraft(event.target.value as AuthMode);
                  setFeedback(null);
                }}
                className={SELECT_CLASS}
              >
                <option value="api_key">x-api-key</option>
                <option value="bearer">Bearer Token</option>
              </select>
            )}
          />
          <SettingsRow
            label="API 密钥"
            description="密钥仅写入系统钥匙串，留空提交将保留既有密钥"
            control={(ids) => (
              <input
                {...ids}
                type="password"
                autoComplete="off"
                value={apiKeyInput}
                disabled={!configReady || busy}
                onChange={(event) => {
                  setApiKeyInput(event.target.value);
                  setFeedback(null);
                }}
                placeholder={apiKeyConfigured ? "已配置，留空保持不变" : "输入 Anthropic API Key"}
                className={FIELD_CLASS}
              />
            )}
          />
          <SettingsRow
            kind="action"
            label="钥匙串状态"
            description={keychainDescription}
            control={(ids) => (
              <Button
                {...ids}
                variant="outline"
                className="h-8 px-3"
                disabled={!configReady || busy || !apiKeyConfigured}
                onClick={() => {
                  void handleClearApiKey();
                }}
              >
                {clearing ? "清除中..." : "清除密钥"}
              </Button>
            )}
          />
        </SettingsGroup>

        {isDesktop && runtimeError && runtimeStatus === null && (
          <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
            无法读取运行时配置：{runtimeError.message}
          </div>
        )}

        {saveError && (
          <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
            {saveError.message}
          </div>
        )}

        <div className="flex items-center justify-between gap-3 px-1">
          <div className="min-w-0 flex-1">
            {feedback ? (
              <p role="status" className="text-ui text-fg-secondary">
                {feedback}
              </p>
            ) : !isDesktop ? (
              <p role="status" className="text-ui text-fg-secondary">
                浏览器预览模式下不可保存连接配置与钥匙串密钥
              </p>
            ) : null}
          </div>
          <Button type="submit" variant="ink" className="h-8 px-4" disabled={!configReady || busy}>
            {saving ? "保存中..." : "保存配置"}
          </Button>
        </div>
      </form>

      <SettingsGroup title="关于">
        <div className="px-4 py-3">{aboutSlot}</div>
      </SettingsGroup>
    </section>
  );
}
