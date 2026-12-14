import Folder from "~icons/lucide/folder";
import FolderOpen from "~icons/lucide/folder-open";
import ShieldCheck from "~icons/lucide/shield-check";
import Wrench from "~icons/lucide/wrench";
import { useId } from "react";

import { Button } from "@/lib/ui/button";
import { SettingsGroup } from "@/shared/settings-group";
import { TerminalShellIcon } from "@/shared/terminal-shell-icon";
import { formatContentTrustLabel } from "@/shared/workspace-trust";
import type { IpcError } from "@/types/ipc-common";
import type {
  RevokeWorkspaceTrustInput,
  SetWorkspaceContentTrustInput,
  WorkspaceTrustEntryDto,
} from "@/types/ipc-policy";

import {
  formatPathAccessLabel,
  formatRevokeTargetKey,
  formatShellDisplayLabel,
} from "./security-policy-draft";

export interface SecurityWorkspaceTrustGroupProps {
  entries: ReadonlyArray<readonly [string, WorkspaceTrustEntryDto]>;
  disabled: boolean;
  statusNote?: string | null;
  revokingTargetKey: string | null;
  canRevoke: boolean;
  canSetContentTrust?: boolean;
  error: IpcError | null;
  onRevoke?: (input: RevokeWorkspaceTrustInput) => void;
  onSetContentTrust?: (input: SetWorkspaceContentTrustInput) => void;
}

interface WorkspaceTrustSectionProps {
  workspaceKey: string;
  entry: WorkspaceTrustEntryDto;
  disabled: boolean;
  revokingTargetKey: string | null;
  canRevoke: boolean;
  canSetContentTrust?: boolean;
  onRevoke?: (input: RevokeWorkspaceTrustInput) => void;
  onSetContentTrust?: (input: SetWorkspaceContentTrustInput) => void;
}

function WorkspaceTrustSection({
  workspaceKey,
  entry,
  disabled,
  revokingTargetKey,
  canRevoke,
  canSetContentTrust = false,
  onRevoke,
  onSetContentTrust,
}: WorkspaceTrustSectionProps) {
  const headingId = useId();
  const hasPrefixes = entry.commandPrefixes.length > 0;
  const hasExtraDirs = entry.extraDirs.length > 0;
  const hasTools = entry.allowedTools.length > 0;
  const contentTrust = entry.contentTrust;
  const contentTrustLabel = formatContentTrustLabel(contentTrust);
  const actionDisabled = disabled || revokingTargetKey !== null;
  const clearAllInput: RevokeWorkspaceTrustInput = { workspaceKey, target: { kind: "all" } };
  const revokeContentTrustInput: RevokeWorkspaceTrustInput = {
    workspaceKey,
    target: { kind: "content_trust" },
  };

  return (
    <section aria-labelledby={headingId} className="space-y-2.5 px-4 py-3">
      <div className="flex items-center justify-between gap-4">
        <div className="flex min-w-0 flex-1 items-center gap-2">
          <FolderOpen size={15} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
          <span
            id={headingId}
            title={workspaceKey}
            className="min-w-0 font-mono text-ui font-medium break-all text-fg"
          >
            {workspaceKey}
          </span>
        </div>
        {canRevoke && onRevoke && (
          <Button
            variant="plain"
            size="sm"
            aria-describedby={headingId}
            aria-busy={revokingTargetKey === formatRevokeTargetKey(clearAllInput) || undefined}
            className="shrink-0 hover:text-danger"
            disabled={actionDisabled}
            onClick={() => onRevoke(clearAllInput)}
          >
            清空
          </Button>
        )}
      </div>

      <div className="space-y-2.5 border-t border-hairline pt-2.5">
        <div className="space-y-1">
          <div className="text-meta font-medium text-fg-secondary">工作区规则与技能内容信任</div>
          <ul aria-label="工作区规则与技能内容信任" className="divide-y divide-hairline">
            <li className="flex min-h-8 flex-wrap items-center justify-between gap-2 py-1">
              <div className="flex min-w-0 flex-1 items-center gap-2">
                <ShieldCheck
                  size={14}
                  strokeWidth={1.6}
                  aria-hidden
                  className={
                    contentTrust === "trusted"
                      ? "shrink-0 text-accent"
                      : "shrink-0 text-fg-secondary"
                  }
                />
                <span
                  className={
                    contentTrust === "trusted"
                      ? "shrink-0 rounded-xs border border-accent-border bg-accent-tint px-1.5 py-0.5 text-meta font-medium text-accent"
                      : "shrink-0 rounded-xs border border-hairline bg-surface-subtle px-1.5 py-0.5 text-meta text-fg-secondary"
                  }
                >
                  {contentTrustLabel}
                </span>
              </div>
              <div className="flex shrink-0 items-center gap-1.5">
                {canSetContentTrust && onSetContentTrust && contentTrust !== "trusted" && (
                  <Button
                    variant="outline"
                    size="xs"
                    aria-describedby={headingId}
                    disabled={actionDisabled}
                    onClick={() =>
                      onSetContentTrust({ workspaceRoot: workspaceKey, decision: "trusted" })
                    }
                  >
                    设为已信任
                  </Button>
                )}
                {canSetContentTrust && onSetContentTrust && contentTrust !== "untrusted" && (
                  <Button
                    variant="outline"
                    size="xs"
                    aria-describedby={headingId}
                    disabled={actionDisabled}
                    onClick={() =>
                      onSetContentTrust({ workspaceRoot: workspaceKey, decision: "untrusted" })
                    }
                  >
                    设为暂不信任
                  </Button>
                )}
                {canRevoke && onRevoke && contentTrust !== undefined && (
                  <Button
                    variant="plain"
                    size="xs"
                    aria-label={`撤销内容信任 ${workspaceKey}`}
                    aria-busy={
                      revokingTargetKey === formatRevokeTargetKey(revokeContentTrustInput) ||
                      undefined
                    }
                    className="shrink-0 hover:text-danger"
                    disabled={actionDisabled}
                    onClick={() => onRevoke(revokeContentTrustInput)}
                  >
                    撤销
                  </Button>
                )}
              </div>
            </li>
          </ul>
        </div>

        {hasPrefixes && (
            <div className="space-y-1">
              <div className="text-meta font-medium text-fg-secondary">命令前缀</div>
              <ul aria-label="已信任的命令前缀" className="divide-y divide-hairline">
                {entry.commandPrefixes.map((rule) => {
                  const commandText = rule.prefix.join(" ");
                  const shellLabel = formatShellDisplayLabel(rule.shell);
                  const revokeInput: RevokeWorkspaceTrustInput = {
                    workspaceKey,
                    target: {
                      kind: "command_prefix",
                      shell: rule.shell,
                      prefix: [...rule.prefix],
                    },
                  };
                  return (
                    <li
                      key={`${rule.shell}:${commandText}`}
                      className="flex min-h-8 items-center justify-between gap-3 py-1"
                    >
                      <div className="flex min-w-0 flex-1 flex-wrap items-center gap-x-2 gap-y-1">
                        <TerminalShellIcon shell={rule.shell} size={14} />
                        <span className="shrink-0 text-meta text-fg-secondary">{shellLabel}</span>
                        <code className="min-w-0 font-mono text-ui break-all text-fg">
                          {commandText}
                        </code>
                      </div>
                      {canRevoke && onRevoke && (
                        <Button
                          variant="plain"
                          size="xs"
                          aria-label={`撤销命令前缀 ${shellLabel} ${commandText}`}
                          aria-busy={
                            revokingTargetKey === formatRevokeTargetKey(revokeInput) || undefined
                          }
                          className="shrink-0 hover:text-danger"
                          disabled={actionDisabled}
                          onClick={() => onRevoke(revokeInput)}
                        >
                          撤销
                        </Button>
                      )}
                    </li>
                  );
                })}
              </ul>
            </div>
          )}

          {hasExtraDirs && (
            <div className="space-y-1">
              <div className="text-meta font-medium text-fg-secondary">额外目录</div>
              <ul aria-label="额外授权目录" className="divide-y divide-hairline">
                {entry.extraDirs.map((dir) => {
                  const accessLabel = formatPathAccessLabel(dir.access);
                  const revokeInput: RevokeWorkspaceTrustInput = {
                    workspaceKey,
                    target: {
                      kind: "extra_dir",
                      canonicalDir: dir.canonicalDir,
                    },
                  };
                  return (
                    <li
                      key={dir.canonicalDir}
                      className="flex min-h-8 items-center justify-between gap-3 py-1"
                    >
                      <div className="flex min-w-0 flex-1 flex-wrap items-center gap-x-2 gap-y-1">
                        <Folder
                          size={14}
                          strokeWidth={1.6}
                          aria-hidden
                          className="shrink-0 text-fg-secondary"
                        />
                        <code className="min-w-0 font-mono text-ui break-all text-fg">
                          {dir.canonicalDir}
                        </code>
                        <span className="shrink-0 rounded-xs border border-hairline bg-surface-subtle px-1.5 py-0.5 text-meta text-fg-secondary">
                          {accessLabel}
                        </span>
                      </div>
                      {canRevoke && onRevoke && (
                        <Button
                          variant="plain"
                          size="xs"
                          aria-label={`撤销额外目录 ${dir.canonicalDir}`}
                          aria-busy={
                            revokingTargetKey === formatRevokeTargetKey(revokeInput) || undefined
                          }
                          className="shrink-0 hover:text-danger"
                          disabled={actionDisabled}
                          onClick={() => onRevoke(revokeInput)}
                        >
                          撤销
                        </Button>
                      )}
                    </li>
                  );
                })}
              </ul>
            </div>
          )}

          {hasTools && (
            <div className="space-y-1">
              <div className="text-meta font-medium text-fg-secondary">外部工具</div>
              <ul aria-label="允许的外部工具" className="divide-y divide-hairline">
                {entry.allowedTools.map((toolName) => {
                  const revokeInput: RevokeWorkspaceTrustInput = {
                    workspaceKey,
                    target: {
                      kind: "tool",
                      toolName,
                    },
                  };
                  return (
                    <li
                      key={toolName}
                      className="flex min-h-8 items-center justify-between gap-3 py-1"
                    >
                      <div className="flex min-w-0 flex-1 items-center gap-2">
                        <Wrench
                          size={14}
                          strokeWidth={1.6}
                          aria-hidden
                          className="shrink-0 text-fg-secondary"
                        />
                        <code className="min-w-0 font-mono text-ui break-all text-fg">{toolName}</code>
                      </div>
                      {canRevoke && onRevoke && (
                        <Button
                          variant="plain"
                          size="xs"
                          aria-label={`撤销外部工具 ${toolName}`}
                          aria-busy={
                            revokingTargetKey === formatRevokeTargetKey(revokeInput) || undefined
                          }
                          className="shrink-0 hover:text-danger"
                          disabled={actionDisabled}
                          onClick={() => onRevoke(revokeInput)}
                        >
                          撤销
                        </Button>
                      )}
                    </li>
                  );
                })}
              </ul>
            </div>
          )}
      </div>
    </section>
  );
}

export function SecurityWorkspaceTrustGroup({
  entries,
  disabled,
  statusNote = null,
  revokingTargetKey,
  canRevoke,
  canSetContentTrust = false,
  error,
  onRevoke,
  onSetContentTrust,
}: SecurityWorkspaceTrustGroupProps) {
  return (
    <div data-security-group="workspace-trust" className="space-y-2">
      <SettingsGroup title="工作区持久信任">
        {statusNote && (
          <div className="px-4 py-3 text-ui text-fg-secondary" role="status">
            {statusNote}
          </div>
        )}
        {entries.length === 0 ? (
          <div className="px-4 py-3 text-ui text-fg-secondary">暂无工作区持久信任</div>
        ) : (
          entries.map(([workspaceKey, entry]) => (
            <WorkspaceTrustSection
              key={workspaceKey}
              workspaceKey={workspaceKey}
              entry={entry}
              disabled={disabled}
              revokingTargetKey={revokingTargetKey}
              canRevoke={canRevoke}
              canSetContentTrust={canSetContentTrust}
              {...(onRevoke ? { onRevoke } : {})}
              {...(onSetContentTrust ? { onSetContentTrust } : {})}
            />
          ))
        )}
      </SettingsGroup>
      {error && (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          {error.message}
        </div>
      )}
    </div>
  );
}
