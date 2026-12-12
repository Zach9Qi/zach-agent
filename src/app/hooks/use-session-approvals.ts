import { useCallback, useEffect, useRef, useState } from "react";

import { normalizeIpcError, resolveApproval } from "@/services/chat";
import type { ChatStreamEnvelope } from "@/types/ipc-chat";
import type { ApprovalDecision } from "@/types/ipc-common";
import type { ApprovalCardItem } from "@/types/ui-chat";

import { EMPTY_APPROVALS, omitRecordKey } from "./session-helpers";

type ApprovalRequestedEnvelope = Extract<ChatStreamEnvelope, { type: "approval_requested" }>;
type ApprovalResolvedEnvelope = Extract<ChatStreamEnvelope, { type: "approval_resolved" }>;

function clearApprovalError(card: ApprovalCardItem): ApprovalCardItem {
  if (!("error" in card)) return card;
  const next: ApprovalCardItem = { ...card };
  delete next.error;
  return next;
}

export function useSessionApprovals(
  isDesktop: boolean,
  onWorkspaceTrustGranted?: () => void,
) {
  const [approvalsBySession, setApprovalsBySession] = useState<
    Record<string, ApprovalCardItem[]>
  >({});
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const recordApprovalRequested = useCallback((envelope: ApprovalRequestedEnvelope) => {
    setApprovalsBySession((prev) => {
      const existing = prev[envelope.sessionId] ?? [];
      const nextCard: ApprovalCardItem = {
        sessionId: envelope.sessionId,
        runId: envelope.runId,
        stepIndex: envelope.stepIndex,
        toolUseId: envelope.toolUseId,
        toolName: envelope.toolName,
        arguments: envelope.arguments,
        reason: envelope.reason,
        rememberOptions: envelope.rememberOptions,
        status: "pending",
      };
      const idx = existing.findIndex(
        (card) => card.runId === envelope.runId && card.toolUseId === envelope.toolUseId,
      );
      const updated =
        idx === -1
          ? [...existing, nextCard]
          : existing.map((card, position) => (position === idx ? nextCard : card));
      return { ...prev, [envelope.sessionId]: updated };
    });
  }, []);

  const recordApprovalResolved = useCallback((envelope: ApprovalResolvedEnvelope) => {
    setApprovalsBySession((prev) => {
      const existing = prev[envelope.sessionId];
      if (!existing) return prev;
      // 审批通过即直接退场并清理内存条目，消除与 SQLite 历史加载的分叉并避免长会话累积（T-053）；
      // 拒绝态保留至切离重拉，用于工具行回退说明、无工具行兜底状态行与过程流免重复展开。
      if (envelope.approved) {
        const remaining = existing.filter(
          (card) => !(card.runId === envelope.runId && card.toolUseId === envelope.toolUseId),
        );
        if (remaining.length === existing.length) return prev;
        return remaining.length === 0
          ? omitRecordKey(prev, envelope.sessionId)
          : { ...prev, [envelope.sessionId]: remaining };
      }
      const updated = existing.map((card) =>
        card.runId === envelope.runId && card.toolUseId === envelope.toolUseId
          ? {
              ...clearApprovalError(card),
              status: "denied" as const,
              ...(envelope.reason ? { resolvedReason: envelope.reason } : {}),
            }
          : card,
      );
      return { ...prev, [envelope.sessionId]: updated };
    });
  }, []);

  const abortRunApprovals = useCallback((sessionId: string, runId: string) => {
    // 取消、失败或任意终态收敛该运行下所有未决审批卡为不可交互已中止态（ADR-0012 第 5 节）。
    setApprovalsBySession((prev) => {
      const existing = prev[sessionId];
      if (!existing) return prev;
      let changed = false;
      const updated = existing.map((card) => {
        if (
          card.runId === runId &&
          (card.status === "pending" || card.status === "submitting")
        ) {
          changed = true;
          return { ...clearApprovalError(card), status: "aborted" as const };
        }
        return card;
      });
      return changed ? { ...prev, [sessionId]: updated } : prev;
    });
  }, []);

  const pruneStaleApprovals = useCallback(
    (sessionId: string, preservedRunIds: ReadonlySet<string>) => {
      // get_session_detail 返回的持久化消息不含 runId；清理不再对应任何保留消息 runId 的已决/已中止历史审批卡，
      // 防止切回非运行态会话后落入 orphanApprovals 错位堆积在对话末尾。
      setApprovalsBySession((prev) => {
        const existing = prev[sessionId];
        if (!existing || existing.length === 0) return prev;
        const remaining = existing.filter(
          (card) =>
            card.status === "pending" ||
            card.status === "submitting" ||
            preservedRunIds.has(card.runId),
        );
        if (remaining.length === existing.length) return prev;
        if (remaining.length === 0) {
          return omitRecordKey(prev, sessionId);
        }
        return { ...prev, [sessionId]: remaining };
      });
    },
    [],
  );

  const clearSessionApprovals = useCallback((sessionId: string) => {
    setApprovalsBySession((prev) => omitRecordKey(prev, sessionId));
  }, []);

  const handleResolveApproval = useCallback(
    (item: ApprovalCardItem, decision: ApprovalDecision) => {
      if (!isDesktop) return;
      setApprovalsBySession((prev) => {
        const existing = prev[item.sessionId];
        if (!existing) return prev;
        return {
          ...prev,
          [item.sessionId]: existing.map((card) =>
            card.runId === item.runId &&
            card.toolUseId === item.toolUseId &&
            card.status === "pending"
              ? {
                  ...clearApprovalError(card),
                  status: "submitting" as const,
                  submittedDecision: decision,
                }
              : card,
          ),
        };
      });

      void resolveApproval({
        sessionId: item.sessionId,
        runId: item.runId,
        toolUseId: item.toolUseId,
        decision,
      }).then(
        (ack) => {
          if (!mountedRef.current) return;
          if (ack.resolved) {
            if (decision.kind === "approve_and_remember" && decision.scope === "workspace") {
              onWorkspaceTrustGranted?.();
            }
            return;
          }
          setApprovalsBySession((prev) => {
            const existing = prev[item.sessionId];
            if (!existing) return prev;
            return {
              ...prev,
              [item.sessionId]: existing.map((card) =>
                card.runId === item.runId &&
                card.toolUseId === item.toolUseId &&
                card.status === "submitting"
                  ? { ...clearApprovalError(card), status: "aborted" as const }
                  : card,
              ),
            };
          });
        },
        (error: unknown) => {
          if (!mountedRef.current) return;
          const normalized = normalizeIpcError(error);
          setApprovalsBySession((prev) => {
            const existing = prev[item.sessionId];
            if (!existing) return prev;
            return {
              ...prev,
              [item.sessionId]: existing.map((card) =>
                card.runId === item.runId &&
                card.toolUseId === item.toolUseId &&
                card.status === "submitting"
                  ? { ...card, status: "pending" as const, error: normalized }
                  : card,
              ),
            };
          });
        },
      );
    },
    [isDesktop, onWorkspaceTrustGranted],
  );

  const getSessionApprovals = useCallback(
    (sessionId: string | null): readonly ApprovalCardItem[] =>
      sessionId !== null ? (approvalsBySession[sessionId] ?? EMPTY_APPROVALS) : EMPTY_APPROVALS,
    [approvalsBySession],
  );

  return {
    getSessionApprovals,
    handleResolveApproval,
    recordApprovalRequested,
    recordApprovalResolved,
    abortRunApprovals,
    pruneStaleApprovals,
    clearSessionApprovals,
  };
}
