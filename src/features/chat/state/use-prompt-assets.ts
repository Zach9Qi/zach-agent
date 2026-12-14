import { useEffect, useMemo, useRef, useState } from "react";

import { getPromptAssetsSnapshot } from "@/services/prompts";
import { resolveWorkspaceContentTrust } from "@/shared/workspace-trust";
import type { SecurityPolicyDto } from "@/types/ipc-policy";
import type { SkillSummaryDto, TemplateSummaryDto } from "@/types/ipc-prompts";

import { filterSafeTemplates } from "../composer/template-expansion";

export interface UsePromptAssetsOptions {
  isDesktop: boolean;
  active: boolean;
  sessionKey: string;
  workspaceRoot: string | null;
  securityPolicy?: SecurityPolicyDto | null | undefined;
}

interface LoadedPromptAssetsState {
  readonly workspaceRoot: string | null;
  readonly trustSignature: string;
  readonly templates: readonly TemplateSummaryDto[];
  readonly skills: readonly SkillSummaryDto[];
}

const EMPTY_TEMPLATES: readonly TemplateSummaryDto[] = [];
const EMPTY_SKILLS: readonly SkillSummaryDto[] = [];

function resolveTrustSignature(
  workspaceRoot: string | null,
  securityPolicy: SecurityPolicyDto | null | undefined,
): string {
  if (workspaceRoot === null || workspaceRoot.trim() === "") {
    return "none";
  }
  if (securityPolicy === undefined || securityPolicy === null) {
    return "unknown";
  }
  return resolveWorkspaceContentTrust(securityPolicy, workspaceRoot).status;
}

/**
 * 按需加载并按作用域缓存当前对话可用的快捷模板与技能清单（T-160）：
 * 仅在会话切换、工作区切换、工作区内容信任态变更或切回对话前景页时刷新快照，
 * 避免每次按键调用 IPC，并在切换工作区/撤销信任时隔离旧工作区资产。
 */
export function usePromptAssets({
  isDesktop,
  active,
  sessionKey,
  workspaceRoot,
  securityPolicy,
}: UsePromptAssetsOptions) {
  const trustSignature = resolveTrustSignature(workspaceRoot, securityPolicy);
  const [loaded, setLoaded] = useState<LoadedPromptAssetsState>({
    workspaceRoot: null,
    trustSignature: "none",
    templates: EMPTY_TEMPLATES,
    skills: EMPTY_SKILLS,
  });

  const wasActiveRef = useRef(active);
  const loadSeqRef = useRef(0);
  const loadedContextKeyRef = useRef<string | null>(null);

  useEffect(() => {
    const becameActive = !wasActiveRef.current && active;
    wasActiveRef.current = active;
    if (!isDesktop || !active) return;

    const contextKey = `${sessionKey}|${workspaceRoot ?? ""}|${trustSignature}`;
    if (!becameActive && loadedContextKeyRef.current === contextKey) {
      return;
    }
    loadedContextKeyRef.current = contextKey;

    let cancelled = false;
    const seq = ++loadSeqRef.current;
    const input = workspaceRoot ? { workspaceRoot } : {};

    getPromptAssetsSnapshot(input).then(
      (snapshot) => {
        if (cancelled || loadSeqRef.current !== seq) return;
        const templates = Array.isArray(snapshot?.templates)
          ? filterSafeTemplates(snapshot.templates)
          : [];
        const skills = Array.isArray(snapshot?.skills) ? snapshot.skills : [];
        setLoaded({
          workspaceRoot,
          trustSignature,
          templates,
          skills,
        });
      },
      () => {
        if (cancelled || loadSeqRef.current !== seq) return;
        setLoaded((prev) => ({
          workspaceRoot,
          trustSignature,
          templates: prev.templates.filter((item) => item.scope !== "workspace"),
          skills: prev.skills.filter((item) => item.scope !== "workspace"),
        }));
      },
    );

    return () => {
      cancelled = true;
    };
  }, [active, isDesktop, sessionKey, trustSignature, workspaceRoot]);

  return useMemo(() => {
    if (!isDesktop) {
      return { templates: EMPTY_TEMPLATES, skills: EMPTY_SKILLS };
    }
    const workspaceScopeMatches =
      loaded.workspaceRoot === workspaceRoot &&
      loaded.trustSignature === trustSignature &&
      trustSignature !== "untrusted" &&
      trustSignature !== "none";
    return {
      templates: workspaceScopeMatches
        ? loaded.templates
        : loaded.templates.filter((item) => item.scope !== "workspace"),
      skills: workspaceScopeMatches
        ? loaded.skills
        : loaded.skills.filter((item) => item.scope !== "workspace"),
    };
  }, [isDesktop, loaded, trustSignature, workspaceRoot]);
}
