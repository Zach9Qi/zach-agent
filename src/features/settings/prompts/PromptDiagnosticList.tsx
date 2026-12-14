import AlertTriangle from "~icons/lucide/alert-triangle";

import type { PromptDiagnosticDto } from "@/types/ipc-prompts";

import { formatDiagnosticMeta } from "./prompt-asset-draft";

export interface PromptDiagnosticListProps {
  diagnostics: readonly PromptDiagnosticDto[];
  ariaLabel: string;
}

/** 展示提示词资产截断与解析失败等内联诊断提示（规则与预设子视图共用）。 */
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
