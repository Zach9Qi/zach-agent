import Check from "~icons/lucide/check";
import Pencil from "~icons/lucide/pencil";
import Trash2 from "~icons/lucide/trash-2";
import X from "~icons/lucide/x";
import { useEffect, useRef, useState } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import type { SessionSummaryDto } from "@/types/ipc-chat";
import type { IpcError } from "@/types/ipc-common";

import { groupSessionsByDate } from "./session-groups";

const ACTION_ICON = { size: 14, strokeWidth: 1.6, "aria-hidden": true } as const;

export interface SessionListProps {
  sessions: readonly SessionSummaryDto[];
  selectedSessionId: string | null;
  activeSessionIds?: ReadonlySet<string>;
  loading?: boolean;
  error?: IpcError | null;
  now?: Date;
  onSelectSession: (sessionId: string) => void;
  onRenameSession: (sessionId: string, title: string) => Promise<boolean>;
  onDeleteSession: (sessionId: string) => Promise<boolean>;
  onClearError?: () => void;
}

// 左栏时间分组会话列表（patterns.md 第 2 节与 ADR-0011 第 7 节）：
// 仅在实体侧栏底色与中性选中填充上布局，内联报错直接使用 text-danger 满足 WCAG AA 对比度。
export function SessionList({
  sessions,
  selectedSessionId,
  activeSessionIds,
  loading = false,
  error = null,
  now,
  onSelectSession,
  onRenameSession,
  onDeleteSession,
  onClearError,
}: SessionListProps) {
  const [editingSessionId, setEditingSessionId] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  const renameInputRef = useRef<HTMLInputElement | null>(null);
  const cancelDeleteBtnRef = useRef<HTMLButtonElement | null>(null);
  const rowButtonRefs = useRef<Map<string, HTMLButtonElement>>(new Map());
  const shouldSelectRenameRef = useRef(false);
  const restoreFocusSessionIdRef = useRef<string | null>(null);

  // 等 submitting 恢复为 false、输入框重新可交互后再聚焦，避免 disabled 状态下 focus() 被浏览器忽略。
  useEffect(() => {
    if (editingSessionId && !submitting) {
      const input = renameInputRef.current;
      if (!input) return;
      input.focus();
      if (shouldSelectRenameRef.current) {
        input.select();
        shouldSelectRenameRef.current = false;
      }
    }
  }, [editingSessionId, submitting]);

  useEffect(() => {
    if (confirmDeleteId && !submitting) {
      cancelDeleteBtnRef.current?.focus();
    }
  }, [confirmDeleteId, submitting]);

  useEffect(() => {
    if (editingSessionId !== null || confirmDeleteId !== null) return;
    const targetId = restoreFocusSessionIdRef.current;
    if (!targetId) return;
    restoreFocusSessionIdRef.current = null;
    rowButtonRefs.current.get(targetId)?.focus();
  }, [editingSessionId, confirmDeleteId]);

  function startRename(session: SessionSummaryDto) {
    onClearError?.();
    restoreFocusSessionIdRef.current = null;
    shouldSelectRenameRef.current = true;
    setConfirmDeleteId(null);
    setEditingSessionId(session.id);
    setRenameDraft(session.title);
  }

  function cancelRename(sessionId: string) {
    onClearError?.();
    shouldSelectRenameRef.current = false;
    restoreFocusSessionIdRef.current = sessionId;
    setEditingSessionId(null);
    setRenameDraft("");
  }

  async function commitRename(sessionId: string) {
    if (submitting) return;
    setSubmitting(true);
    try {
      const ok = await onRenameSession(sessionId, renameDraft);
      if (ok) {
        shouldSelectRenameRef.current = false;
        restoreFocusSessionIdRef.current = sessionId;
        setEditingSessionId(null);
        setRenameDraft("");
      }
    } finally {
      setSubmitting(false);
    }
  }

  function startDeleteConfirm(sessionId: string) {
    onClearError?.();
    restoreFocusSessionIdRef.current = null;
    shouldSelectRenameRef.current = false;
    setEditingSessionId(null);
    setRenameDraft("");
    setConfirmDeleteId(sessionId);
  }

  function cancelDeleteConfirm(sessionId: string) {
    onClearError?.();
    restoreFocusSessionIdRef.current = sessionId;
    setConfirmDeleteId(null);
  }

  async function commitDelete(sessionId: string) {
    if (submitting) return;
    setSubmitting(true);
    try {
      const ok = await onDeleteSession(sessionId);
      if (ok) {
        restoreFocusSessionIdRef.current = null;
        setConfirmDeleteId(null);
      }
    } finally {
      setSubmitting(false);
    }
  }

  const groups = groupSessionsByDate(sessions, now);

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-2 py-2">
      {error && (
        <p role="alert" className="mb-2 px-2.5 py-1 text-meta break-words text-danger">
          {error.message}
        </p>
      )}
      {loading && sessions.length === 0 ? (
        <p role="status" className="px-2.5 py-2 text-meta text-fg-secondary">
          正在加载会话
        </p>
      ) : groups.length === 0 ? (
        <p className="px-2.5 py-2 text-meta text-fg-secondary">暂无历史会话</p>
      ) : (
        groups.map((group) => (
          <section key={group.label} aria-label={group.label} className="mt-4 first:mt-0">
            <h3 className="px-2.5 pb-1 text-meta text-fg-secondary">{group.label}</h3>
            <ul className="space-y-0.5">
              {group.sessions.map((session) => {
                const isSelected = session.id === selectedSessionId;
                const isRunning = session.isActive || Boolean(activeSessionIds?.has(session.id));

                if (editingSessionId === session.id) {
                  return (
                    <li key={session.id}>
                      <form
                        onSubmit={(event) => {
                          event.preventDefault();
                          void commitRename(session.id);
                        }}
                        className="flex h-[34px] w-full min-w-0 items-center gap-1 rounded-sm bg-fill-selected px-1.5"
                      >
                        <input
                          ref={renameInputRef}
                          type="text"
                          aria-label="编辑会话标题"
                          value={renameDraft}
                          disabled={submitting}
                          onChange={(event) => setRenameDraft(event.target.value)}
                          onKeyDown={(event) => {
                            if (event.key === "Escape") {
                              event.preventDefault();
                              event.stopPropagation();
                              cancelRename(session.id);
                            }
                          }}
                          className="h-6 min-w-0 flex-1 rounded-xs border border-border-strong bg-surface-raised px-1.5 text-ui text-fg outline-none focus:ring-1 focus:ring-accent"
                        />
                        <Button
                          type="submit"
                          size="icon-sm"
                          aria-label="确认重命名"
                          disabled={submitting}
                          className="shrink-0 text-fg"
                        >
                          <Check {...ACTION_ICON} />
                        </Button>
                        <Button
                          size="icon-sm"
                          aria-label="取消重命名"
                          disabled={submitting}
                          className="shrink-0"
                          onClick={() => cancelRename(session.id)}
                        >
                          <X {...ACTION_ICON} />
                        </Button>
                      </form>
                    </li>
                  );
                }

                if (confirmDeleteId === session.id) {
                  return (
                    <li key={session.id}>
                      <div
                        data-session-id={session.id}
                        role="group"
                        aria-label={`确认删除会话：${session.title}`}
                        onKeyDown={(event) => {
                          if (event.key === "Escape") {
                            event.preventDefault();
                            event.stopPropagation();
                            cancelDeleteConfirm(session.id);
                          }
                        }}
                        className="flex h-[34px] w-full min-w-0 items-center gap-1 rounded-sm px-2"
                      >
                        <span className="min-w-0 flex-1 truncate text-meta text-fg">删除此会话？</span>
                        <Button
                          ref={cancelDeleteBtnRef}
                          size="xs"
                          aria-label="取消删除"
                          disabled={submitting}
                          className="shrink-0 px-1.5"
                          onClick={() => cancelDeleteConfirm(session.id)}
                        >
                          取消
                        </Button>
                        <Button
                          variant="danger"
                          size="xs"
                          aria-label="确认删除"
                          disabled={submitting || isRunning}
                          className="shrink-0 px-1.5 text-danger"
                          onClick={() => void commitDelete(session.id)}
                        >
                          删除
                        </Button>
                      </div>
                    </li>
                  );
                }

                return (
                  <li key={session.id}>
                    <div
                      data-session-id={session.id}
                      className={cn(
                        "group relative flex h-[34px] w-full min-w-0 items-center rounded-sm transition-colors duration-140 ease-apple",
                        isSelected
                          ? "bg-surface-raised font-medium text-fg shadow-card"
                          : "text-fg-secondary hover:bg-fill-hover hover:text-fg",
                      )}
                    >
                      <button
                        ref={(node) => {
                          if (node) {
                            rowButtonRefs.current.set(session.id, node);
                          } else {
                            rowButtonRefs.current.delete(session.id);
                          }
                        }}
                        type="button"
                        aria-current={isSelected ? "true" : undefined}
                        onClick={() => onSelectSession(session.id)}
                        className="flex h-full min-w-0 flex-1 items-center gap-2 rounded-sm px-2.5 text-left text-ui focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
                      >
                        <span className="min-w-0 flex-1 truncate">{session.title}</span>
                        {isRunning && (
                          <span
                            aria-label="正在生成"
                            className="size-1.5 shrink-0 rounded-full bg-accent dot-accent-halo animate-breathe"
                          />
                        )}
                      </button>
                      <div className="flex w-0 shrink-0 items-center gap-0.5 overflow-hidden opacity-0 transition-opacity duration-140 ease-apple group-focus-within:w-auto group-focus-within:overflow-visible group-focus-within:pr-1 group-focus-within:opacity-100 group-hover:w-auto group-hover:overflow-visible group-hover:pr-1 group-hover:opacity-100">
                        <Button
                          size="icon-sm"
                          aria-label={`重命名会话：${session.title}`}
                          title="重命名"
                          onClick={() => startRename(session)}
                        >
                          <Pencil {...ACTION_ICON} />
                        </Button>
                        <Button
                          variant="danger"
                          size="icon-sm"
                          aria-label={`删除会话：${session.title}`}
                          title={isRunning ? "生成中不可删除" : "删除"}
                          disabled={isRunning}
                          onClick={() => startDeleteConfirm(session.id)}
                        >
                          <Trash2 {...ACTION_ICON} />
                        </Button>
                      </div>
                    </div>
                  </li>
                );
              })}
            </ul>
          </section>
        ))
      )}
    </div>
  );
}
