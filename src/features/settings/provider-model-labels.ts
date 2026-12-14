import type { ProviderProfileDto } from "@/types/ipc-provider";

import { formatCustomHost } from "./provider-profile-draft";

/** 为服务商生成展示名；若多个服务商同名，依次附加主机名或配置 ID 区分。 */
export function resolveProviderDisplayLabels(
  profiles: readonly ProviderProfileDto[],
): Map<string, string> {
  const nameCounts = new Map<string, number>();
  for (const profile of profiles) {
    const key = profile.name.trim();
    nameCounts.set(key, (nameCounts.get(key) ?? 0) + 1);
  }

  const hostCandidates = new Map<string, string>();
  const hostCandidateCounts = new Map<string, number>();
  for (const profile of profiles) {
    const base = profile.name.trim();
    if ((nameCounts.get(base) ?? 0) <= 1) continue;
    const host = profile.baseUrl ? formatCustomHost(profile.baseUrl) : "";
    const candidate = host ? `${profile.name} · ${host}` : "";
    if (candidate) {
      hostCandidates.set(profile.id, candidate);
      hostCandidateCounts.set(candidate, (hostCandidateCounts.get(candidate) ?? 0) + 1);
    }
  }

  const labels = new Map<string, string>();
  for (const profile of profiles) {
    const base = profile.name.trim();
    if ((nameCounts.get(base) ?? 0) <= 1) {
      labels.set(profile.id, profile.name);
      continue;
    }
    const candidate = hostCandidates.get(profile.id);
    if (candidate && (hostCandidateCounts.get(candidate) ?? 0) === 1) {
      labels.set(profile.id, candidate);
    } else {
      labels.set(profile.id, `${profile.name} · ${profile.id}`);
    }
  }
  return labels;
}

/** 找出在多个服务商下重复出现的模型 ID，便于列表行内清晰区分归属。 */
export function findDuplicateModelNames(entries: readonly { readonly model: string }[]): Set<string> {
  const counts = new Map<string, number>();
  for (const entry of entries) {
    counts.set(entry.model, (counts.get(entry.model) ?? 0) + 1);
  }
  const duplicates = new Set<string>();
  for (const [model, count] of counts) {
    if (count > 1) {
      duplicates.add(model);
    }
  }
  return duplicates;
}
