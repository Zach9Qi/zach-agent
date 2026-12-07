import type { SessionSummaryDto } from "@/types/ipc-chat";

export type SessionDateGroupLabel = "今天" | "昨天" | "更早";

export interface SessionDateGroup {
  label: SessionDateGroupLabel;
  sessions: SessionSummaryDto[];
}

// 按本地日历零点切分“今天 / 昨天 / 更早”，避免跨月、跨年或夏令时按固定 86400s 偏移误判。
export function groupSessionsByDate(
  sessions: readonly SessionSummaryDto[],
  now: Date = new Date(),
): SessionDateGroup[] {
  const todayStart = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const yesterdayStart = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1).getTime();

  const today: SessionSummaryDto[] = [];
  const yesterday: SessionSummaryDto[] = [];
  const earlier: SessionSummaryDto[] = [];

  for (const session of sessions) {
    if (session.updatedAtMs >= todayStart) {
      today.push(session);
    } else if (session.updatedAtMs >= yesterdayStart) {
      yesterday.push(session);
    } else {
      earlier.push(session);
    }
  }

  const groups: SessionDateGroup[] = [];
  if (today.length > 0) groups.push({ label: "今天", sessions: today });
  if (yesterday.length > 0) groups.push({ label: "昨天", sessions: yesterday });
  if (earlier.length > 0) groups.push({ label: "更早", sessions: earlier });
  return groups;
}
