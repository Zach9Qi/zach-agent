import { matchesQuery, tokenizeQuery } from "@/lib/search-query";
import { combineModels } from "@/shared/provider-models";
import type { ProviderProfileDto } from "@/types/ipc-provider";

import type { ModelProbeState } from "./model-probe-state";
import { formatCustomHost } from "./provider-profile-draft";

export const ALL_PROVIDERS_FILTER = "all";

export interface TestableModelEntry {
  key: string;
  profile: ProviderProfileDto;
  model: string;
  synced: boolean;
  custom: boolean;
}

export interface ProbeSummary {
  queued: number;
  testing: number;
  ok: number;
  error: number;
  inFlight: number;
  completed: number;
  failedEntries: TestableModelEntry[];
}

export interface SelectionSummary {
  filteredSelectedCount: number;
  allFilteredSelected: boolean;
  someFilteredSelected: boolean;
}

export function makeModelProbeKey(profileId: string, model: string): string {
  return `${profileId}::${model}`;
}

export function buildTestableModelEntries(
  profiles: readonly ProviderProfileDto[],
): TestableModelEntry[] {
  const entries: TestableModelEntry[] = [];
  for (const profile of profiles) {
    const models = combineModels(profile.syncedModels, profile.customModels);
    for (const item of models) {
      entries.push({
        key: makeModelProbeKey(profile.id, item.id),
        profile,
        model: item.id,
        synced: item.synced,
        custom: item.custom,
      });
    }
  }
  return entries;
}

export function filterTestableModelEntries(
  entries: readonly TestableModelEntry[],
  providerFilter: string,
  query: string,
): TestableModelEntry[] {
  const scoped =
    providerFilter === ALL_PROVIDERS_FILTER
      ? entries
      : entries.filter((entry) => entry.profile.id === providerFilter);
  if (tokenizeQuery(query).length === 0) {
    return [...scoped];
  }
  return scoped.filter((entry) =>
    matchesQuery(
      query,
      entry.model,
      entry.profile.name,
      entry.profile.id,
      entry.profile.preset,
      entry.profile.baseUrl ? formatCustomHost(entry.profile.baseUrl) : undefined,
    ),
  );
}

export function pruneSelectedKeys(
  selectedKeys: ReadonlySet<string>,
  entries: readonly TestableModelEntry[],
): Set<string> {
  const valid = new Set(entries.map((entry) => entry.key));
  const next = new Set<string>();
  for (const key of selectedKeys) {
    if (valid.has(key)) {
      next.add(key);
    }
  }
  return next;
}

export function resolveSelectionSummary(
  filteredEntries: readonly TestableModelEntry[],
  selectedKeys: ReadonlySet<string>,
): SelectionSummary {
  let filteredSelectedCount = 0;
  for (const entry of filteredEntries) {
    if (selectedKeys.has(entry.key)) {
      filteredSelectedCount += 1;
    }
  }
  const total = filteredEntries.length;
  return {
    filteredSelectedCount,
    allFilteredSelected: total > 0 && filteredSelectedCount === total,
    someFilteredSelected: filteredSelectedCount > 0 && filteredSelectedCount < total,
  };
}

export function toggleSelectAllFiltered(
  selectedKeys: ReadonlySet<string>,
  filteredEntries: readonly TestableModelEntry[],
): Set<string> {
  const { allFilteredSelected } = resolveSelectionSummary(filteredEntries, selectedKeys);
  const next = new Set(selectedKeys);
  if (allFilteredSelected) {
    for (const entry of filteredEntries) {
      next.delete(entry.key);
    }
  } else {
    for (const entry of filteredEntries) {
      next.add(entry.key);
    }
  }
  return next;
}

export function buildBatchTargets(
  selectedKeys: ReadonlySet<string>,
  entries: readonly TestableModelEntry[],
): TestableModelEntry[] {
  return entries.filter((entry) => selectedKeys.has(entry.key));
}

export function summarizeProbeStates(
  entries: readonly TestableModelEntry[],
  probeStates: Readonly<Record<string, ModelProbeState>>,
): ProbeSummary {
  let queued = 0;
  let testing = 0;
  let ok = 0;
  let error = 0;
  const failedEntries: TestableModelEntry[] = [];

  for (const entry of entries) {
    const state = probeStates[entry.key];
    if (!state) continue;
    switch (state.status) {
      case "queued":
        queued += 1;
        break;
      case "testing":
        testing += 1;
        break;
      case "ok":
        ok += 1;
        break;
      case "error":
        error += 1;
        failedEntries.push(entry);
        break;
    }
  }

  return {
    queued,
    testing,
    ok,
    error,
    inFlight: queued + testing,
    completed: ok + error,
    failedEntries,
  };
}
