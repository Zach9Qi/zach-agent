import { Check, Pencil, Plus, RefreshCw, Trash2, X } from "lucide-react";
import { useRef, useState, type FormEvent } from "react";

import { Button } from "@/lib/ui/button";
import { Dialog } from "@/lib/ui/dialog";
import { Select, type SelectOption } from "@/lib/ui/select";
import { SettingsGroup, SettingsRow } from "@/lib/ui/settings-group";
import { normalizeIpcError } from "@/services/chat";
import type { IpcError } from "@/types/ipc-common";
import type {
  AuthMode,
  OpenAiMaxTokensParam,
  OpenAiSystemRole,
  ProtocolKind,
  ProviderProfileDto,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SyncProviderModelsInput,
  SyncProviderModelsResult,
} from "@/types/ipc-provider";

import {
  matchSettingsQuery,
  profileMatchesQuery,
  PROVIDERS_SECTION_KEYWORDS,
  tokenizeQuery,
} from "./settings-index";

export interface ProviderProfilesSectionProps {
  isDesktop: boolean;
  runtimeStatus: RuntimeStatusDto | null;
  runtimeLoading: boolean;
  runtimeError: IpcError | null;
  searchQuery?: string;
  onSaveProfile: (input: SaveProviderProfileInput) => Promise<void>;
  onDeleteProfile: (profileId: string) => Promise<void>;
  onSyncModels: (input: SyncProviderModelsInput) => Promise<SyncProviderModelsResult>;
  onSelectActiveModel: (profileId: string, model: string) => Promise<void>;
}

const PROTOCOL_OPTIONS: readonly SelectOption<ProtocolKind>[] = [
  { value: "anthropic_messages", label: "Anthropic Messages" },
  { value: "openai_chat_completions", label: "OpenAI Chat Completions" },
  { value: "openai_responses", label: "OpenAI Responses" },
];

const AUTH_MODE_OPTIONS: readonly SelectOption<AuthMode>[] = [
  { value: "api_key", label: "x-api-key" },
  { value: "bearer", label: "Bearer Token" },
];

const SYSTEM_ROLE_OPTIONS: readonly SelectOption<OpenAiSystemRole>[] = [
  { value: "developer", label: "developer（标准）" },
  { value: "system", label: "system（兼容网关）" },
];

const MAX_TOKENS_OPTIONS: readonly SelectOption<OpenAiMaxTokensParam>[] = [
  { value: "max_completion_tokens", label: "max_completion_tokens" },
  { value: "max_tokens", label: "max_tokens" },
];

const INCLUDE_USAGE_OPTIONS: readonly SelectOption<"on" | "off">[] = [
  { value: "on", label: "开启" },
  { value: "off", label: "关闭" },
];

const PROTOCOL_SHORT_LABELS: Record<ProtocolKind, string> = {
  anthropic_messages: "Anthropic",
  openai_chat_completions: "OpenAI Chat",
  openai_responses: "OpenAI Responses",
};

const PROTOCOL_DEFAULT_BASE_URL: Record<ProtocolKind, string> = {
  anthropic_messages: "https://api.anthropic.com",
  openai_chat_completions: "https://api.openai.com",
  openai_responses: "https://api.openai.com",
};

const FIELD_CLASS =
  "h-8 w-60 max-w-full rounded-sm border border-border-strong bg-surface-canvas px-2.5 text-ui text-fg placeholder:text-fg-tertiary focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50";

interface ProfileDraft {
  isNew: boolean;
  id: string;
  name: string;
  protocol: ProtocolKind;
  baseUrl: string;
  authMode: AuthMode;
  maxOutputTokensInput: string;
  systemRole: OpenAiSystemRole;
  maxTokensParam: OpenAiMaxTokensParam;
  includeUsage: boolean;
  syncedModels: string[];
  customModels: string[];
  preferredModel: string | null;
  apiKeyInput: string;
  // 记录编辑前的协议与地址，用于判断是否允许不填新密钥直接复用已存钥匙串同步模型。
  savedProtocol?: ProtocolKind;
  savedBaseUrl?: string;
  savedKeyConfigured: boolean;
}

const MIN_MAX_OUTPUT_TOKENS = 1;
const MAX_MAX_OUTPUT_TOKENS = 1_000_000;

function parseMaxOutputTokensInput(
  raw: string,
): { ok: true; value: number | null } | { ok: false; message: string } {
  const trimmed = raw.trim();
  if (trimmed === "") {
    return { ok: true, value: null };
  }
  if (!/^\d+$/.test(trimmed)) {
    return {
      ok: false,
      message: `最大输出 Token 须为 ${MIN_MAX_OUTPUT_TOKENS} 到 ${MAX_MAX_OUTPUT_TOKENS} 之间的整数`,
    };
  }
  const parsed = Number(trimmed);
  if (
    !Number.isSafeInteger(parsed) ||
    parsed < MIN_MAX_OUTPUT_TOKENS ||
    parsed > MAX_MAX_OUTPUT_TOKENS
  ) {
    return {
      ok: false,
      message: `最大输出 Token 须为 ${MIN_MAX_OUTPUT_TOKENS} 到 ${MAX_MAX_OUTPUT_TOKENS} 之间的整数`,
    };
  }
  return { ok: true, value: parsed };
}

function generateProfileId(protocol: ProtocolKind, existingIds: readonly string[]): string {
  const prefix =
    protocol === "anthropic_messages"
      ? "anthropic"
      : protocol === "openai_chat_completions"
        ? "openai-chat"
        : "openai-responses";
  const used = new Set(existingIds);
  for (let index = 1; index <= 999; index += 1) {
    const candidate = `${prefix}-${index}`;
    if (!used.has(candidate)) return candidate;
  }
  return `${prefix}-${Date.now()}`;
}

function createDraftFromProfile(
  profile: ProviderProfileDto,
  activeProfileId: string | null,
  activeModel: string | null,
): ProfileDraft {
  const available = combineModels(profile.syncedModels, profile.customModels);
  const preferred =
    activeProfileId === profile.id && activeModel && available.some((m) => m.id === activeModel)
      ? activeModel
      : (available[0]?.id ?? null);
  return {
    isNew: false,
    id: profile.id,
    name: profile.name,
    protocol: profile.protocol,
    baseUrl: profile.baseUrl,
    authMode: profile.anthropic?.authMode ?? "api_key",
    maxOutputTokensInput:
      profile.anthropic?.maxOutputTokens != null
        ? String(profile.anthropic.maxOutputTokens)
        : "",
    systemRole: profile.openaiChat?.systemRole ?? "developer",
    maxTokensParam: profile.openaiChat?.maxTokensParam ?? "max_completion_tokens",
    includeUsage: profile.openaiChat?.includeUsage ?? true,
    syncedModels: [...profile.syncedModels],
    customModels: [...profile.customModels],
    preferredModel: preferred,
    apiKeyInput: "",
    savedProtocol: profile.protocol,
    savedBaseUrl: profile.baseUrl,
    savedKeyConfigured: profile.apiKeyConfigured,
  };
}

function createNewDraft(existingIds: readonly string[]): ProfileDraft {
  const protocol: ProtocolKind = "anthropic_messages";
  return {
    isNew: true,
    id: generateProfileId(protocol, existingIds),
    name: "",
    protocol,
    baseUrl: PROTOCOL_DEFAULT_BASE_URL[protocol],
    authMode: "api_key",
    maxOutputTokensInput: "",
    systemRole: "developer",
    maxTokensParam: "max_completion_tokens",
    includeUsage: true,
    syncedModels: [],
    customModels: [],
    preferredModel: null,
    apiKeyInput: "",
    savedKeyConfigured: false,
  };
}

interface CombinedModelEntry {
  id: string;
  synced: boolean;
  custom: boolean;
}

function combineModels(synced: readonly string[], custom: readonly string[]): CombinedModelEntry[] {
  const map = new Map<string, CombinedModelEntry>();
  for (const id of synced) {
    map.set(id, { id, synced: true, custom: false });
  }
  for (const id of custom) {
    const existing = map.get(id);
    if (existing) {
      existing.custom = true;
    } else {
      map.set(id, { id, synced: false, custom: true });
    }
  }
  return [...map.values()];
}

export function ProviderProfilesSection({
  isDesktop,
  runtimeStatus,
  runtimeLoading,
  runtimeError,
  searchQuery = "",
  onSaveProfile,
  onDeleteProfile,
  onSyncModels,
  onSelectActiveModel,
}: ProviderProfilesSectionProps) {
  const [draft, setDraft] = useState<ProfileDraft | null>(null);
  const [manualModelInput, setManualModelInput] = useState("");
  const [modelFilter, setModelFilter] = useState("");
  const [saving, setSaving] = useState(false);
  const [clearingKey, setClearingKey] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const [dialogError, setDialogError] = useState<IpcError | null>(null);
  const [dialogFeedback, setDialogFeedback] = useState<string | null>(null);

  const [deleteTarget, setDeleteTarget] = useState<ProviderProfileDto | null>(null);
  const [deleting, setDeleting] = useState(false);
  const [deleteError, setDeleteError] = useState<IpcError | null>(null);
  const cancelDeleteRef = useRef<HTMLButtonElement>(null);

  const [switchingKey, setSwitchingKey] = useState<string | null>(null);
  const [pageError, setPageError] = useState<IpcError | null>(null);
  const [pageFeedback, setPageFeedback] = useState<string | null>(null);

  const configReady = isDesktop && runtimeStatus !== null;
  const profiles = runtimeStatus?.profiles ?? [];
  const activeProfileId = runtimeStatus?.activeProfileId ?? null;
  const activeModel = runtimeStatus?.activeModel ?? null;
  const editorBusy = saving || clearingKey || syncing;
  const busy = editorBusy || deleting || switchingKey !== null;

  // 当后端更新了正在编辑的 Profile（如清除密钥或保存后），同步刷新草稿里的 savedKeyConfigured。
  const liveEditingProfile =
    draft && !draft.isNew ? (profiles.find((p) => p.id === draft.id) ?? null) : null;
  const effectiveKeyConfigured = liveEditingProfile
    ? liveEditingProfile.apiKeyConfigured
    : (draft?.savedKeyConfigured ?? false);

  function openNewEditor() {
    if (!configReady || busy) return;
    setPageError(null);
    setPageFeedback(null);
    setDialogError(null);
    setDialogFeedback(null);
    setManualModelInput("");
    setModelFilter("");
    setDraft(createNewDraft(profiles.map((p) => p.id)));
  }

  function openEditEditor(profile: ProviderProfileDto) {
    if (!configReady || busy) return;
    setPageError(null);
    setPageFeedback(null);
    setDialogError(null);
    setDialogFeedback(null);
    setManualModelInput("");
    setModelFilter("");
    setDraft(createDraftFromProfile(profile, activeProfileId, activeModel));
  }

  function closeEditor() {
    if (editorBusy) return;
    setDraft(null);
    setManualModelInput("");
    setModelFilter("");
    setDialogError(null);
    setDialogFeedback(null);
  }

  function openDeleteDialog(profile: ProviderProfileDto) {
    if (!configReady || busy) return;
    setPageError(null);
    setPageFeedback(null);
    setDeleteError(null);
    setDeleteTarget(profile);
  }

  function closeDeleteDialog() {
    if (deleting) return;
    setDeleteTarget(null);
    setDeleteError(null);
  }

  function handleProtocolChange(nextProtocol: ProtocolKind) {
    setDraft((prev) => {
      if (!prev) return null;
      const wasDefaultUrl = Object.values(PROTOCOL_DEFAULT_BASE_URL).includes(prev.baseUrl.trim());
      return {
        ...prev,
        protocol: nextProtocol,
        baseUrl:
          prev.isNew && wasDefaultUrl ? PROTOCOL_DEFAULT_BASE_URL[nextProtocol] : prev.baseUrl,
      };
    });
    setDialogFeedback(null);
  }

  function handleAddManualModel() {
    if (!draft) return;
    const trimmed = manualModelInput.trim();
    if (!trimmed) return;
    setDraft((prev) => {
      if (!prev) return null;
      if (prev.customModels.includes(trimmed)) return prev;
      const nextCustom = [...prev.customModels, trimmed];
      return {
        ...prev,
        customModels: nextCustom,
        preferredModel: prev.preferredModel ?? trimmed,
      };
    });
    setManualModelInput("");
    setDialogFeedback(null);
  }

  function handleRemoveModel(modelId: string) {
    setDraft((prev) => {
      if (!prev) return null;
      const nextSynced = prev.syncedModels.filter((m) => m !== modelId);
      const nextCustom = prev.customModels.filter((m) => m !== modelId);
      const remaining = combineModels(nextSynced, nextCustom);
      const nextPreferred =
        prev.preferredModel === modelId ? (remaining[0]?.id ?? null) : prev.preferredModel;
      return {
        ...prev,
        syncedModels: nextSynced,
        customModels: nextCustom,
        preferredModel: nextPreferred,
      };
    });
  }

  async function handleSyncModels() {
    if (!draft || !configReady || busy) return;
    setSyncing(true);
    setDialogError(null);
    setDialogFeedback(null);

    const payload: SyncProviderModelsInput = {
      ...(!draft.isNew ? { profileId: draft.id } : {}),
      protocol: draft.protocol,
      baseUrl: draft.baseUrl.trim(),
      ...(draft.protocol === "anthropic_messages"
        ? { anthropic: { authMode: draft.authMode } }
        : {}),
      ...(draft.apiKeyInput !== "" ? { apiKey: draft.apiKeyInput } : {}),
    };

    try {
      const result = await onSyncModels(payload);
      setDraft((prev) => {
        if (!prev) return null;
        // 严格保留 customModels，仅替换 syncedModels（ADR-0013 第 2 节）。
        const nextSynced = result.models;
        const available = combineModels(nextSynced, prev.customModels);
        const nextPreferred =
          prev.preferredModel && available.some((m) => m.id === prev.preferredModel)
            ? prev.preferredModel
            : (available[0]?.id ?? null);
        return {
          ...prev,
          syncedModels: nextSynced,
          preferredModel: nextPreferred,
        };
      });
      setDialogFeedback(`已同步 ${result.models.length} 个可用模型（自定义模型已保留）`);
    } catch (error) {
      setDialogError(normalizeIpcError(error));
    } finally {
      setSyncing(false);
    }
  }

  function buildSavePayload(
    current: ProfileDraft,
    options: { clearApiKey?: boolean; activate?: boolean; maxOutputTokens?: number | null },
  ): SaveProviderProfileInput {
    const clearApiKey = options.clearApiKey ?? false;
    const available = combineModels(current.syncedModels, current.customModels);
    const preferred =
      current.preferredModel && available.some((m) => m.id === current.preferredModel)
        ? current.preferredModel
        : (available[0]?.id ?? null);
    const parsedMaxTokens =
      options.maxOutputTokens !== undefined
        ? options.maxOutputTokens
        : (() => {
            const parsed = parseMaxOutputTokensInput(current.maxOutputTokensInput);
            return parsed.ok ? parsed.value : null;
          })();
    return {
      id: current.id.trim(),
      name: current.name.trim(),
      protocol: current.protocol,
      baseUrl: current.baseUrl.trim(),
      ...(current.protocol === "anthropic_messages"
        ? { anthropic: { authMode: current.authMode, maxOutputTokens: parsedMaxTokens } }
        : {}),
      ...(current.protocol === "openai_chat_completions"
        ? {
            openaiChat: {
              systemRole: current.systemRole,
              maxTokensParam: current.maxTokensParam,
              includeUsage: current.includeUsage,
            },
          }
        : {}),
      syncedModels: current.syncedModels,
      customModels: current.customModels,
      ...(!clearApiKey && current.apiKeyInput !== "" ? { apiKey: current.apiKeyInput } : {}),
      ...(clearApiKey ? { clearApiKey: true } : {}),
      ...(options.activate !== undefined ? { activate: options.activate } : {}),
      ...(preferred !== null ? { preferredModel: preferred } : {}),
    };
  }

  async function handleSaveSubmit(event: FormEvent<HTMLFormElement>, activateAfterSave = false) {
    event.preventDefault();
    if (!draft || !configReady || busy) return;

    let maxOutputTokens: number | null = null;
    if (draft.protocol === "anthropic_messages") {
      const parsed = parseMaxOutputTokensInput(draft.maxOutputTokensInput);
      if (!parsed.ok) {
        setDialogError({
          code: "INVALID_INPUT",
          message: parsed.message,
          retryable: false,
        });
        setDialogFeedback(null);
        return;
      }
      maxOutputTokens = parsed.value;
    }

    setSaving(true);
    setDialogError(null);
    setDialogFeedback(null);

    try {
      const payload = buildSavePayload(draft, {
        activate: activateAfterSave || draft.isNew || draft.id === activeProfileId,
        maxOutputTokens,
      });
      await onSaveProfile(payload);
      // 保存成功后关闭对话框并销毁临时草稿，绝不在内存中滞留明文密钥。
      setDraft(null);
      setManualModelInput("");
      setModelFilter("");
      setDialogError(null);
      setDialogFeedback(null);
      setPageError(null);
      setPageFeedback("连接配置已保存");
    } catch (error) {
      setDialogError(normalizeIpcError(error));
    } finally {
      setSaving(false);
    }
  }

  async function handleClearApiKey() {
    if (!draft || draft.isNew || !configReady || busy || !effectiveKeyConfigured) return;

    setClearingKey(true);
    setDialogError(null);
    setDialogFeedback(null);

    const existing = profiles.find((p) => p.id === draft.id);
    const snapshot: ProfileDraft = existing
      ? createDraftFromProfile(existing, activeProfileId, activeModel)
      : draft;

    try {
      await onSaveProfile(buildSavePayload(snapshot, { clearApiKey: true }));
      setDraft((prev) =>
        prev ? { ...prev, apiKeyInput: "", savedKeyConfigured: false } : null,
      );
      setDialogFeedback("已清除该配置在系统钥匙串中的密钥");
    } catch (error) {
      setDialogError(normalizeIpcError(error));
    } finally {
      setClearingKey(false);
    }
  }

  async function handleConfirmDelete() {
    if (!deleteTarget || !configReady || deleting) return;
    const targetId = deleteTarget.id;
    setDeleting(true);
    setDeleteError(null);

    try {
      await onDeleteProfile(targetId);
      if (draft?.id === targetId) {
        setDraft(null);
      }
      setDeleteTarget(null);
      setPageError(null);
      setPageFeedback("已删除连接配置并清理系统钥匙串密钥");
    } catch (error) {
      setDeleteError(normalizeIpcError(error));
    } finally {
      setDeleting(false);
    }
  }

  async function handleQuickActivate(profile: ProviderProfileDto) {
    if (!configReady || busy) return;
    const firstModel = profile.syncedModels[0] ?? profile.customModels[0];
    if (!firstModel) return;
    const key = `${profile.id}:${firstModel}`;
    setSwitchingKey(key);
    setPageError(null);
    setPageFeedback(null);
    try {
      await onSelectActiveModel(profile.id, firstModel);
      setPageFeedback(`已切换为「${profile.name} · ${firstModel}」`);
    } catch (error) {
      setPageError(normalizeIpcError(error));
    } finally {
      setSwitchingKey(null);
    }
  }

  const combinedDraftModels = draft ? combineModels(draft.syncedModels, draft.customModels) : [];
  const normalizedFilter = modelFilter.trim().toLowerCase();
  const filteredDraftModels = normalizedFilter
    ? combinedDraftModels.filter((item) => item.id.toLowerCase().includes(normalizedFilter))
    : combinedDraftModels;

  const listStatusNote = !isDesktop
    ? "浏览器预览模式未连接系统钥匙串，不可新增、同步或保存连接配置"
    : runtimeError && runtimeStatus === null
      ? null
      : runtimeLoading || runtimeStatus === null
        ? "正在读取连接配置与系统钥匙串状态"
        : null;

  const isSearching = tokenizeQuery(searchQuery).length > 0;
  const matchesSectionOverview = !isSearching || matchSettingsQuery(searchQuery, PROVIDERS_SECTION_KEYWORDS);
  const visibleProfiles = matchesSectionOverview
    ? profiles
    : profiles.filter((profile) => profileMatchesQuery(profile, searchQuery));

  return (
    <div className="space-y-4">
      <SettingsGroup title="模型与连接配置">
        {listStatusNote && (
          <div className="px-4 py-3 text-ui text-fg-secondary" role="status">
            {listStatusNote}
          </div>
        )}

        {configReady && profiles.length === 0 && (
          <div className="px-4 py-3 text-ui text-fg-secondary">
            暂无已保存的连接配置，点击下方按钮新增 Anthropic、OpenAI Chat 或 OpenAI Responses 配置。
          </div>
        )}

        {visibleProfiles.map((profile) => {
          const isCurrent = profile.id === activeProfileId;
          const totalModels = combineModels(profile.syncedModels, profile.customModels).length;
          const summaryParts = [
            PROTOCOL_SHORT_LABELS[profile.protocol],
            profile.baseUrl,
            profile.apiKeyConfigured ? "已存密钥" : "未配密钥",
            `${totalModels} 个模型`,
          ];
          if (isCurrent && activeModel) {
            summaryParts.unshift(`当前：${activeModel}`);
          } else if (isCurrent) {
            summaryParts.unshift("当前激活");
          }

          return (
            <SettingsRow
              key={profile.id}
              kind="action"
              label={profile.name}
              description={summaryParts.join(" · ")}
              control={(ids) => (
                <div className="flex shrink-0 items-center gap-1">
                  {!isCurrent && totalModels > 0 && (
                    <Button
                      variant="plain"
                      className="h-7 px-2"
                      disabled={!configReady || busy}
                      onClick={() => void handleQuickActivate(profile)}
                    >
                      启用
                    </Button>
                  )}
                  <Button
                    {...ids}
                    variant="plain"
                    aria-label={`编辑 ${profile.name}`}
                    title="编辑配置"
                    className="size-7"
                    disabled={!configReady || busy}
                    onClick={() => openEditEditor(profile)}
                  >
                    <Pencil size={14} strokeWidth={1.6} aria-hidden />
                  </Button>
                  <Button
                    variant="plain"
                    aria-label={`删除连接配置 ${profile.name}`}
                    title="删除配置"
                    className="size-7 text-fg-secondary hover:text-danger"
                    disabled={!configReady || busy}
                    onClick={() => openDeleteDialog(profile)}
                  >
                    <Trash2 size={14} strokeWidth={1.6} aria-hidden />
                  </Button>
                </div>
              )}
            />
          );
        })}

        {matchesSectionOverview && (
          <SettingsRow
            kind="action"
            label="新增连接配置"
            description="同一协议可添加多个独立 URL 与钥匙串密钥的配置（如官方端点与企业中转网关）"
            control={(ids) => (
              <Button
                {...ids}
                variant="outline"
                className="h-8 gap-1.5 px-3"
                disabled={!configReady || busy}
                onClick={openNewEditor}
              >
                <Plus size={14} strokeWidth={1.6} aria-hidden />
                <span>新增配置</span>
              </Button>
            )}
          />
        )}
      </SettingsGroup>

      {isDesktop && runtimeError && runtimeStatus === null && (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          无法读取运行时配置：{runtimeError.message}
        </div>
      )}

      {pageError && (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          {pageError.message}
        </div>
      )}

      {pageFeedback && (
        <p role="status" className="px-1 text-ui text-fg-secondary">
          {pageFeedback}
        </p>
      )}

      <Dialog
        open={draft !== null}
        size="lg"
        title={draft?.isNew ? "新增连接配置" : `编辑连接配置：${draft?.name || draft?.id || ""}`}
        description="同一协议可独立维护网关地址、系统钥匙串密钥与可用模型列表"
        closeDisabled={editorBusy}
        onClose={closeEditor}
        onSubmit={(event) => void handleSaveSubmit(event)}
        footer={
          <div className="space-y-2.5">
            {dialogError && (
              <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
                {dialogError.message}
              </div>
            )}
            <div className="flex items-center justify-between gap-3">
              <div className="min-w-0 flex-1">
                {dialogFeedback && (
                  <p role="status" className="text-meta text-fg-secondary">
                    {dialogFeedback}
                  </p>
                )}
              </div>
              <div className="flex shrink-0 items-center gap-2">
                <Button variant="outline" className="h-8 px-3" disabled={editorBusy} onClick={closeEditor}>
                  取消
                </Button>
                <Button type="submit" variant="ink" className="h-8 px-4" disabled={!configReady || editorBusy}>
                  {saving ? "保存中..." : "保存配置"}
                </Button>
              </div>
            </div>
          </div>
        }
      >
        {draft && (
          <div className="space-y-4">
            <SettingsGroup title="连接与凭据">
              <SettingsRow
                label="配置名称"
                description="用于区分同协议的多个网关与账号（如“Anthropic 官方”“公司中转”）"
                control={(ids) => (
                  <input
                    {...ids}
                    type="text"
                    value={draft.name}
                    disabled={!configReady || editorBusy}
                    onChange={(event) => {
                      const value = event.target.value;
                      setDraft((prev) => (prev ? { ...prev, name: value } : null));
                      setDialogFeedback(null);
                    }}
                    placeholder="例如：Anthropic 官方"
                    className={FIELD_CLASS}
                  />
                )}
              />

              <SettingsRow
                label="协议类型"
                description="三协议均通过微内核协议无关 IR 调度，跨协议切模型自动安全降级推理块"
                control={(ids) => (
                  <Select
                    {...ids}
                    value={draft.protocol}
                    options={PROTOCOL_OPTIONS}
                    disabled={!configReady || editorBusy}
                    onValueChange={handleProtocolChange}
                  />
                )}
              />

              <SettingsRow
                label="Base URL"
                description="仅允许 http 或 https 网关根地址，不支持内嵌凭据或查询参数"
                control={(ids) => (
                  <input
                    {...ids}
                    type="text"
                    value={draft.baseUrl}
                    disabled={!configReady || editorBusy}
                    onChange={(event) => {
                      const value = event.target.value;
                      setDraft((prev) => (prev ? { ...prev, baseUrl: value } : null));
                      setDialogFeedback(null);
                    }}
                    placeholder={PROTOCOL_DEFAULT_BASE_URL[draft.protocol]}
                    className={FIELD_CLASS}
                  />
                )}
              />

              {draft.protocol === "anthropic_messages" && (
                <>
                  <SettingsRow
                    label="认证模式"
                    description="选择 Anthropic 上游 API 密钥请求头格式"
                    control={(ids) => (
                      <Select
                        {...ids}
                        value={draft.authMode}
                        options={AUTH_MODE_OPTIONS}
                        disabled={!configReady || editorBusy}
                        onValueChange={(value) => {
                          setDraft((prev) => (prev ? { ...prev, authMode: value } : null));
                          setDialogFeedback(null);
                        }}
                      />
                    )}
                  />
                  <SettingsRow
                    label="最大输出 Token"
                    description="可选（1–1000000）；留空按推理强度自动选择默认上限"
                    control={(ids) => (
                      <input
                        {...ids}
                        type="text"
                        inputMode="numeric"
                        value={draft.maxOutputTokensInput}
                        disabled={!configReady || editorBusy}
                        onChange={(event) => {
                          const value = event.target.value;
                          setDraft((prev) =>
                            prev ? { ...prev, maxOutputTokensInput: value } : null,
                          );
                          setDialogError(null);
                          setDialogFeedback(null);
                        }}
                        placeholder="留空使用默认"
                        className={FIELD_CLASS}
                      />
                    )}
                  />
                </>
              )}

              {draft.protocol === "openai_chat_completions" && (
                <>
                  <SettingsRow
                    label="系统提示词角色"
                    description="OpenAI 官方默认使用 developer，部分兼容网关需切为 system"
                    control={(ids) => (
                      <Select
                        {...ids}
                        value={draft.systemRole}
                        options={SYSTEM_ROLE_OPTIONS}
                        disabled={!configReady || editorBusy}
                        onValueChange={(value) => {
                          setDraft((prev) => (prev ? { ...prev, systemRole: value } : null));
                          setDialogFeedback(null);
                        }}
                      />
                    )}
                  />
                  <SettingsRow
                    label="输出上限字段"
                    description="兼容仅识别 max_tokens 的旧版 OpenAI 网关"
                    control={(ids) => (
                      <Select
                        {...ids}
                        value={draft.maxTokensParam}
                        options={MAX_TOKENS_OPTIONS}
                        disabled={!configReady || editorBusy}
                        onValueChange={(value) => {
                          setDraft((prev) => (prev ? { ...prev, maxTokensParam: value } : null));
                          setDialogFeedback(null);
                        }}
                      />
                    )}
                  />
                  <SettingsRow
                    label="流式用量统计"
                    description="在流式请求中附带 stream_options.include_usage"
                    control={(ids) => (
                      <Select
                        {...ids}
                        value={draft.includeUsage ? "on" : "off"}
                        options={INCLUDE_USAGE_OPTIONS}
                        disabled={!configReady || editorBusy}
                        onValueChange={(value) => {
                          const includeUsage = value === "on";
                          setDraft((prev) => (prev ? { ...prev, includeUsage } : null));
                          setDialogFeedback(null);
                        }}
                      />
                    )}
                  />
                </>
              )}

              {draft.protocol === "openai_responses" && (
                <SettingsRow
                  kind="action"
                  label="会话状态模式"
                  description="固定采用无状态 store: false，保证跨配置与跨协议切换历史一致"
                  control={() => <span className="text-meta text-fg-secondary">无状态</span>}
                />
              )}

              <SettingsRow
                label="API 密钥"
                description="按配置隔离写入系统钥匙串，留空提交将保留该配置既有密钥"
                control={(ids) => (
                  <input
                    {...ids}
                    type="password"
                    autoComplete="off"
                    value={draft.apiKeyInput}
                    disabled={!configReady || editorBusy}
                    onChange={(event) => {
                      const value = event.target.value;
                      setDraft((prev) => (prev ? { ...prev, apiKeyInput: value } : null));
                      setDialogFeedback(null);
                    }}
                    placeholder={effectiveKeyConfigured ? "已配置，留空保持不变" : "输入 API 密钥"}
                    className={FIELD_CLASS}
                  />
                )}
              />

              <SettingsRow
                kind="action"
                label="钥匙串状态"
                description={
                  draft.isNew
                    ? "保存配置后密钥将独立存入系统钥匙串"
                    : effectiveKeyConfigured
                      ? "已存入系统钥匙串"
                      : "尚未配置密钥"
                }
                control={(ids) => (
                  <Button
                    {...ids}
                    variant="outline"
                    className="h-8 px-3"
                    disabled={!configReady || editorBusy || draft.isNew || !effectiveKeyConfigured}
                    onClick={() => void handleClearApiKey()}
                  >
                    {clearingKey ? "清除中..." : "清除密钥"}
                  </Button>
                )}
              />
            </SettingsGroup>

            <SettingsGroup title="可用模型">
              <SettingsRow
                kind="action"
                label="同步可用模型"
                description="调用协议 /v1/models 自动同步；重新同步不会覆盖已手动添加的模型"
                control={(ids) => (
                  <Button
                    {...ids}
                    variant="outline"
                    className="h-8 gap-1.5 px-3"
                    disabled={!configReady || editorBusy || draft.baseUrl.trim() === ""}
                    onClick={() => void handleSyncModels()}
                  >
                    <RefreshCw size={14} strokeWidth={1.6} aria-hidden />
                    <span>{syncing ? "同步中..." : "同步模型"}</span>
                  </Button>
                )}
              />

              <SettingsRow
                label="手动添加模型"
                description="补充网关未在 /v1/models 返回的自定义模型标识"
                control={(ids) => (
                  <div className="flex items-center gap-1.5">
                    <input
                      {...ids}
                      type="text"
                      value={manualModelInput}
                      disabled={!configReady || editorBusy}
                      onChange={(event) => setManualModelInput(event.target.value)}
                      onKeyDown={(event) => {
                        if (event.key === "Enter") {
                          event.preventDefault();
                          handleAddManualModel();
                        }
                      }}
                      placeholder="例如：claude-sonnet-4-5"
                      className="h-8 w-44 rounded-sm border border-border-strong bg-surface-canvas px-2.5 text-ui text-fg placeholder:text-fg-tertiary focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50"
                    />
                    <Button
                      variant="outline"
                      className="h-8 px-3"
                      disabled={!configReady || editorBusy || manualModelInput.trim() === ""}
                      onClick={handleAddManualModel}
                    >
                      添加
                    </Button>
                  </div>
                )}
              />

              <div className="space-y-2 px-4 py-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="text-ui text-fg">
                    可用模型列表（{combinedDraftModels.length}）
                  </span>
                  {combinedDraftModels.length > 0 && (
                    <input
                      type="search"
                      aria-label="筛选可用模型"
                      value={modelFilter}
                      onChange={(event) => setModelFilter(event.target.value)}
                      onKeyDown={(event) => {
                        if (event.key === "Enter") {
                          event.preventDefault();
                        }
                      }}
                      placeholder="关键字筛选..."
                      className="h-7 w-44 rounded-sm border border-border-strong bg-surface-canvas px-2 text-meta text-fg placeholder:text-fg-tertiary focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
                    />
                  )}
                </div>

                {combinedDraftModels.length === 0 ? (
                  <p className="text-meta text-fg-secondary">
                    尚未配置可用模型，请点击上方“同步模型”或手动添加模型标识。
                  </p>
                ) : filteredDraftModels.length === 0 ? (
                  <p className="text-meta text-fg-secondary">无匹配“{modelFilter}”的模型。</p>
                ) : (
                  <ul
                    aria-label="模型列表"
                    className="max-h-[160px] divide-y divide-hairline overflow-y-auto rounded-sm bg-surface-canvas"
                  >
                    {filteredDraftModels.map((entry) => {
                      const isPreferred = draft.preferredModel === entry.id;
                      const sourceLabel =
                        entry.synced && entry.custom
                          ? "同步 · 自定义"
                          : entry.synced
                            ? "同步"
                            : "自定义";
                      return (
                        <li
                          key={entry.id}
                          className="flex items-center justify-between gap-2 px-3 py-1.5 text-ui"
                        >
                          <button
                            type="button"
                            onClick={() =>
                              setDraft((prev) =>
                                prev ? { ...prev, preferredModel: entry.id } : null,
                              )
                            }
                            className={`flex min-w-0 flex-1 items-center gap-2 rounded-xs px-1.5 py-0.5 text-left transition-colors duration-140 ease-apple hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none ${
                              isPreferred ? "font-medium text-fg" : "text-fg-secondary"
                            }`}
                          >
                            <span className="flex size-3.5 shrink-0 items-center justify-center">
                              {isPreferred && <Check size={14} strokeWidth={1.6} aria-hidden />}
                            </span>
                            <span className="truncate font-mono text-meta">{entry.id}</span>
                            <span className="shrink-0 text-meta text-fg-secondary">{sourceLabel}</span>
                          </button>
                          <Button
                            variant="plain"
                            aria-label={`移除模型 ${entry.id}`}
                            title="移除模型"
                            className="size-6 rounded-xs text-fg-secondary hover:text-danger"
                            disabled={editorBusy}
                            onClick={() => handleRemoveModel(entry.id)}
                          >
                            <X size={13} strokeWidth={1.6} aria-hidden />
                          </Button>
                        </li>
                      );
                    })}
                  </ul>
                )}
              </div>
            </SettingsGroup>
          </div>
        )}
      </Dialog>

      <Dialog
        open={deleteTarget !== null}
        size="sm"
        title="删除连接配置"
        closeDisabled={deleting}
        initialFocusRef={cancelDeleteRef}
        onClose={closeDeleteDialog}
        footer={
          <div className="space-y-2.5">
            {deleteError && (
              <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
                {deleteError.message}
              </div>
            )}
            <div className="flex items-center justify-end gap-2">
              <Button
                ref={cancelDeleteRef}
                variant="outline"
                className="h-8 px-3"
                disabled={deleting}
                onClick={closeDeleteDialog}
              >
                取消
              </Button>
              <Button
                variant="destructive"
                className="h-8 px-3.5"
                disabled={deleting}
                onClick={() => void handleConfirmDelete()}
              >
                {deleting ? "删除中..." : "确认删除"}
              </Button>
            </div>
          </div>
        }
      >
        {deleteTarget && (
          <div className="space-y-2 text-ui text-fg">
            <p className="break-words">
              确定删除连接配置「{deleteTarget.name}」吗？此操作将同时清除该配置保存在系统钥匙串中的
              API 密钥，且无法撤销。
            </p>
            {deleteTarget.id === activeProfileId && (
              <p className="text-meta text-fg-secondary">
                该配置当前处于激活状态，删除后将自动切换至其余可用配置或清空激活模型。
              </p>
            )}
          </div>
        )}
      </Dialog>
    </div>
  );
}
