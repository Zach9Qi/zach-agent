import AlertTriangle from "~icons/lucide/alert-triangle";

import type { PromptDiagnosticDto } from "@/types/ipc-prompts";

import { formatDiagnosticMeta } from "./prompt-asset-draft";

export interface PromptDiagnosticListProps {
  diagnostics: readonly PromptDiagnosticDto[];
  ariaLabel: string;
}

/** 展示提示词资产截断与解析失败等内联诊断提示（各子视图共用）。 */
export function PromptDiagnosticList({ diagnostics, ariaLabel }: PromptDiagnosticListProps) {
  if (diagnostics.length === 0) {
    return null;
  }

  return (
    <div className="space-y-2" aria-label={ariaLabel}>
      {diagnostics.map((diagnostic, idx) => {
        const isError = diagnostic.severity === "error";
        const meta = formatDiagnosticMeta(diagnostic);
        return (
          <div
            key={`${diagnostic.code}-${diagnostic.sourcePath ?? idx}`}
            role="status"
            className={
              isError
                ? "flex items-start gap-2 rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger"
                : "flex items-start gap-2 rounded-sm bg-warning-soft px-3 py-2 text-ui text-warning"
            }
          >
            <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" aria-hidden="true" />
            <div className="min-w-0 space-y-0.5">
              <p>{diagnostic.message}</p>
              {meta && <p className="break-all font-mono text-meta opacity-90">{meta}</p>}
            </div>
          </div>
        );
      })}
    </div>
  );
}

export interface WorkspaceScopeEmptyNoticeProps {
  workspaceRoot?: string | undefined;
  workspaceTrusted: boolean;
  assetLabel: string;
  trustedEmptyHint: string;
  unboundEmptyHint: string;
}

/** 未信任或空工作区只读资产提示块（规则、技能、快捷模板子视图共用）。 */
export function WorkspaceScopeEmptyNotice({
  workspaceRoot,
  workspaceTrusted,
  assetLabel,
  trustedEmptyHint,
  unboundEmptyHint,
}: WorkspaceScopeEmptyNoticeProps) {
  if (workspaceRoot && !workspaceTrusted) {
    return (
      <div className="px-4 py-4 text-ui text-fg-secondary">
        当前工作区（<span className="font-mono text-meta">{workspaceRoot}</span>
        ）尚未受信任，已跳过加载{assetLabel}；前往「安全与权限」信任该工作区后生效。
      </div>
    );
  }
  return (
    <div className="px-4 py-4 text-ui text-fg-secondary">
      {workspaceRoot ? trustedEmptyHint : unboundEmptyHint}
    </div>
  );
}
