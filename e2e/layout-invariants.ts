import { expect } from "@playwright/test";
import type { Locator, Page } from "@playwright/test";

export interface ChatLayoutMetrics {
  gapBelowComposer: number;
  horizontalOverflow: number;
}

// 测量主画布滚动容器与底部悬浮输入舱的几何关系，防止类似 T-040→T-042（收折步骤 sr-only
// 越过裁剪层撑出 255px 空白）或窄屏横向溢出静默回归。
export async function measureChatLayout(page: Page): Promise<ChatLayoutMetrics> {
  return page.evaluate(() => {
    const main = document.querySelector("main");
    const scroller = main?.parentElement;
    const form = main?.querySelector("form");
    if (!scroller || !form) {
      throw new Error("缺少主画布滚动容器或输入舱表单");
    }
    const metricsBar = main?.querySelector("[data-session-metrics]");
    const bottomAnchor = metricsBar ?? form;
    const scrollerRect = scroller.getBoundingClientRect();
    const anchorRect = bottomAnchor.getBoundingClientRect();
    return {
      gapBelowComposer: scrollerRect.bottom - anchorRect.bottom,
      horizontalOverflow: scroller.scrollWidth - scroller.clientWidth,
    };
  });
}

export async function assertChatLayoutInvariants(
  page: Page,
  options?: { maxComposerBottomGapPx?: number },
): Promise<ChatLayoutMetrics> {
  const maxGap = options?.maxComposerBottomGapPx ?? 20;
  const metrics = await measureChatLayout(page);
  expect(metrics.gapBelowComposer).toBeGreaterThanOrEqual(0);
  expect(metrics.gapBelowComposer).toBeLessThanOrEqual(maxGap);
  expect(metrics.horizontalOverflow).toBeLessThanOrEqual(1);
  return metrics;
}

// 与 harness/eslint/design-guard.js 的 NON_TEXT_INPUT_TYPES 保持同一份清单。
const NON_TEXT_INPUT_TYPES = ["checkbox", "radio", "range", "hidden", "submit", "reset", "button", "image"];

export interface ScopedInputRhythmIssue {
  label: string;
  height: number;
  width: number;
  reasons: string[];
}

export interface FramedButtonHeightIssue {
  label: string;
  variant: string;
  height: number;
}

export interface SectionHeaderGapIssue {
  title: string;
  gap: number;
}

export interface SettingsControlMetrics {
  fieldWidths: number[];
  fieldHeights: number[];
  fieldRights: number[];
  segmentedHeights: number[];
  untiered: string[];
  scopedInputRhythmIssues: ScopedInputRhythmIssue[];
  inlinePairHeightMismatches: string[];
  framedButtonHeightIssues: FramedButtonHeightIssue[];
  sectionHeaderGapIssues: SectionHeaderGapIssue[];
}

export interface AssertSettingsControlOptions {
  minFields?: number;
  fieldWidthPx?: number;
  controlHeightPx?: number;
  /** 已知待修的跨区输入/搜索框高度或宽度偏差（按可访问名登记），双向棘轮：新增报错、已修未删同样报错。 */
  knownScopedInputDebt?: readonly string[];
  /** 已知待修的同行输入与按钮高度不一致（按 `输入名 ↔ 按钮名` 登记），双向棘轮。 */
  knownInlinePairDebt?: readonly string[];
  /** 已知待修的跨区实框/实心页面级按钮高度偏差（按可访问名登记），双向棘轮。 */
  knownFramedButtonDebt?: readonly string[];
  /** 已知待修的同作用域分组头到内容体间距偏差（按分组标题登记），双向棘轮。 */
  knownSectionHeaderGapDebt?: readonly string[];
}

// 设置行控件宽度与高度阶梯（docs/design/patterns.md 第 7 节“行内控件宽度与高度”）及跨区节奏守卫（G-15）：
// 1) 同一作用域内所有 field 档控件（TextField、Select、FieldCluster）等宽（240px）、同高（32px）且右缘对齐；
// 2) 行内默认 md 档 SegmentedControl 同样保持 32px 高度；
// 3) [data-settings-row] 之外的可见文本输入/搜索/下拉框同样校验高度与限宽档位，同行紧邻按钮须与输入控件等高；
// 4) 跨区实框/实心页面级按钮（outline / ink / destructive，跳过列表项内按钮及特殊几何钮）保持同高（32px）；
// 5) 同作用域分组（[data-settings-section]）标题行到内容体间距统一为 8px（mb-2）。
export async function measureSettingsControls(
  scope: Locator,
  options?: { fieldWidthPx?: number; controlHeightPx?: number },
): Promise<SettingsControlMetrics> {
  const expectedWidth = options?.fieldWidthPx ?? 240;
  const expectedHeight = options?.controlHeightPx ?? 32;
  return scope.evaluate(
    (root, { nonTextTypes, fieldWidth, controlHeight }) => {
      const nonTextExclusion = nonTextTypes.map((t) => `:not([type="${t}"])`).join("");
      const inputSelector = `[data-settings-row] input${nonTextExclusion}`;
      const anyTextInputSelector = `input${nonTextExclusion}, [role="searchbox"], [role="combobox"]`;
      const visible = (el: Element) => {
        const rect = el.getBoundingClientRect();
        return rect.width > 0 && rect.height > 0;
      };
      const accessibleName = (el: Element): string => {
        const aria = el.getAttribute("aria-label")?.trim();
        if (aria) return aria;
        if (el instanceof HTMLElement && el.id) {
          const byFor = root.querySelector(`label[for="${CSS.escape(el.id)}"]`)?.textContent?.trim();
          if (byFor) return byFor;
        }
        const placeholder = el.getAttribute("placeholder")?.trim();
        if (placeholder) return placeholder;
        const text = el.textContent?.trim();
        if (text) return text.slice(0, 40);
        return el.tagName.toLowerCase();
      };

      const fields = [...root.querySelectorAll('[data-settings-row] [data-control-width="field"]')].filter(visible);
      const segmented = [
        ...root.querySelectorAll('[data-settings-row] [role="radiogroup"][data-control-size="md"]'),
      ].filter(visible);
      const untiered = [
        ...root.querySelectorAll(
          `[data-settings-row] [role="combobox"], ${inputSelector}, [data-settings-row] textarea`,
        ),
      ]
        .filter(visible)
        .filter((el) => !el.hasAttribute("data-control-width"))
        .map((el) => el.outerHTML.slice(0, 120));

      const scopedInputRhythmIssues: Array<{
        label: string;
        height: number;
        width: number;
        reasons: string[];
      }> = [];
      const inlinePairHeightMismatches: string[] = [];
      const seenPairs = new Set<string>();

      const allInputs = [...root.querySelectorAll(anyTextInputSelector)].filter(visible);
      for (const el of allInputs) {
        const rect = el.getBoundingClientRect();
        const inputLabel = accessibleName(el);

        // 检查 1：沿单行紧密外包容器上溯（穿透 SearchField 内部层与合规宽度包装盒，遇 [data-settings-row] 或多行容器即停），
        // 校验同行相邻输入控件与非绝对定位操作按钮高度一致（允许 ≤ 1px 像素舍入差）。
        let rowParent: Element | null = el.parentElement;
        for (let depth = 0; depth < 4 && rowParent && rowParent !== root; depth += 1) {
          if (rowParent.hasAttribute("data-settings-row")) break;
          const style = window.getComputedStyle(rowParent);
          const isFlexRow = style.display.includes("flex") && style.flexDirection.startsWith("row");
          const parentRect = rowParent.getBoundingClientRect();
          if (!isFlexRow && parentRect.height > rect.height + 24) break;
          if (isFlexRow) {
            const inputCenterY = rect.top + rect.height / 2;
            for (const child of Array.from(rowParent.children)) {
              if (child === el || child.contains(el)) continue;
              const btn =
                child.tagName === "BUTTON"
                  ? child
                  : child.children.length === 1 && child.children[0]?.tagName === "BUTTON"
                    ? child.children[0]
                    : null;
              if (!btn || !visible(btn) || btn === el) continue;
              const btnStyle = window.getComputedStyle(btn);
              if (btnStyle.position === "absolute" || btnStyle.position === "fixed") continue;
              const btnRect = btn.getBoundingClientRect();
              const btnCenterY = btnRect.top + btnRect.height / 2;
              if (Math.abs(btnCenterY - inputCenterY) > Math.max(btnRect.height, rect.height) / 2) {
                continue;
              }
              if (Math.abs(btnRect.height - rect.height) > 1) {
                const pairKey = `${inputLabel} ↔ ${accessibleName(btn)}`;
                if (!seenPairs.has(pairKey)) {
                  seenPairs.add(pairKey);
                  inlinePairHeightMismatches.push(pairKey);
                }
              }
            }
          }
          rowParent = rowParent.parentElement;
        }

        // 检查 2：[data-settings-row] 之外的独立输入/搜索/下拉框同样守卫高度与限宽档位。
        if (el.closest("[data-settings-row]")) continue;
        const reasons: string[] = [];
        if (Math.abs(rect.height - controlHeight) > 1) {
          reasons.push(`height=${Math.round(rect.height)}px(!=${controlHeight}px)`);
        }

        const widthTier = el.getAttribute("data-control-width") ?? el.closest("[data-control-width]")?.getAttribute("data-control-width");
        if (widthTier !== "fill" && widthTier !== "compact") {
          // 沿等宽单层包装盒上溯到最近 flex-row 容器，判定该输入框是否被人为限宽而非铺满剩余空间。
          let box: Element = el;
          while (box.parentElement && box.parentElement !== root) {
            const pRect = box.parentElement.getBoundingClientRect();
            if (Math.abs(pRect.width - rect.width) <= 2) {
              box = box.parentElement;
            } else {
              break;
            }
          }
          const flexHost = box.parentElement;
          if (flexHost && flexHost !== root) {
            const hostStyle = window.getComputedStyle(flexHost);
            if (hostStyle.display.includes("flex") && hostStyle.flexDirection.startsWith("row")) {
              const hostRect = flexHost.getBoundingClientRect();
              const padX =
                (Number.parseFloat(hostStyle.paddingLeft) || 0) +
                (Number.parseFloat(hostStyle.paddingRight) || 0);
              const borderX =
                (Number.parseFloat(hostStyle.borderLeftWidth) || 0) +
                (Number.parseFloat(hostStyle.borderRightWidth) || 0);
              const colGap = Number.parseFloat(hostStyle.columnGap) || 0;
              const visibleChildren = Array.from(flexHost.children).filter(visible);
              const totalGap = Math.max(0, visibleChildren.length - 1) * colGap;
              const siblingsWidth = visibleChildren
                .filter((child) => child !== box)
                .reduce((sum, child) => sum + child.getBoundingClientRect().width, 0);
              const availableForBox = hostRect.width - padX - borderX - totalGap - siblingsWidth;
              const isArtificiallyCapped = availableForBox - rect.width > 40;
              if (isArtificiallyCapped && Math.abs(rect.width - fieldWidth) > 1) {
                reasons.push(`width=${Math.round(rect.width)}px(!=${fieldWidth}px)`);
              }
            }
          }
        }

        if (reasons.length > 0) {
          scopedInputRhythmIssues.push({
            label: inputLabel,
            height: rect.height,
            width: rect.width,
            reasons,
          });
        }
      }

      // 检查 3（H-070）：跨区实框/实心页面级按钮等高守卫，跳过列表项内紧凑操作、圆形悬浮钮与窗口三键。
      const framedButtonHeightIssues: Array<{
        label: string;
        variant: string;
        height: number;
      }> = [];
      const framedButtons = [
        ...root.querySelectorAll(
          'button[data-button-variant="outline"], button[data-button-variant="ink"], button[data-button-variant="destructive"]',
        ),
      ].filter(visible);
      for (const btn of framedButtons) {
        if (btn.closest("li")) continue;
        if (btn.classList.contains("rounded-full") || btn.classList.contains("rounded-none")) {
          continue;
        }
        const rect = btn.getBoundingClientRect();
        if (Math.abs(rect.height - controlHeight) > 1) {
          framedButtonHeightIssues.push({
            label: accessibleName(btn),
            variant: btn.getAttribute("data-button-variant") ?? "",
            height: Math.round(rect.height * 10) / 10,
          });
        }
      }

      // 检查 4（H-070）：同作用域分组头（[data-settings-section-header]）到紧随可见内容体的间距统一为 8px（mb-2）。
      const sectionHeaderGapIssues: Array<{ title: string; gap: number }> = [];
      const sections = [
        ...(root.matches("[data-settings-section]") ? [root] : []),
        ...root.querySelectorAll("[data-settings-section]"),
      ].filter(visible);
      for (const section of sections) {
        const header = [...section.querySelectorAll("[data-settings-section-header]")].find(
          (el) => el.closest("[data-settings-section]") === section,
        );
        if (!header || !visible(header)) continue;
        let next: Element | null = header.nextElementSibling;
        while (next && !visible(next)) {
          next = next.nextElementSibling;
        }
        if (!next) continue;
        const gap = next.getBoundingClientRect().top - header.getBoundingClientRect().bottom;
        if (Math.abs(gap - 8) > 1) {
          sectionHeaderGapIssues.push({
            title: header.textContent?.trim().slice(0, 30) || "section",
            gap: Math.round(gap),
          });
        }
      }

      return {
        fieldWidths: fields.map((el) => el.getBoundingClientRect().width),
        fieldHeights: fields.map((el) => el.getBoundingClientRect().height),
        fieldRights: fields.map((el) => el.getBoundingClientRect().right),
        segmentedHeights: segmented.map((el) => el.getBoundingClientRect().height),
        untiered,
        scopedInputRhythmIssues,
        inlinePairHeightMismatches,
        framedButtonHeightIssues,
        sectionHeaderGapIssues,
      };
    },
    { nonTextTypes: NON_TEXT_INPUT_TYPES, fieldWidth: expectedWidth, controlHeight: expectedHeight },
  );
}

export async function assertSettingsControlWidths(
  scope: Locator,
  options?: AssertSettingsControlOptions,
): Promise<SettingsControlMetrics> {
  const expectedWidth = options?.fieldWidthPx ?? 240;
  const expectedHeight = options?.controlHeightPx ?? 32;
  const metrics = await measureSettingsControls(scope, {
    fieldWidthPx: expectedWidth,
    controlHeightPx: expectedHeight,
  });
  expect(metrics.untiered).toEqual([]);
  expect(metrics.fieldWidths.length).toBeGreaterThanOrEqual(options?.minFields ?? 1);
  for (const width of metrics.fieldWidths) {
    expect(Math.abs(width - expectedWidth)).toBeLessThanOrEqual(1);
  }
  for (const height of [...metrics.fieldHeights, ...metrics.segmentedHeights]) {
    expect(Math.abs(height - expectedHeight)).toBeLessThanOrEqual(1);
  }
  const rights = metrics.fieldRights;
  if (rights.length > 0) {
    expect(Math.max(...rights) - Math.min(...rights)).toBeLessThanOrEqual(1);
  }
  const actualScopedDebt = [...new Set(metrics.scopedInputRhythmIssues.map((i) => i.label))].sort();
  const expectedScopedDebt = [...new Set(options?.knownScopedInputDebt ?? [])].sort();
  expect(
    actualScopedDebt,
    `跨区输入/搜索框节奏校验未通过（新增违规须修复，已修复存量须移除 knownScopedInputDebt）：${JSON.stringify(metrics.scopedInputRhythmIssues)}`,
  ).toEqual(expectedScopedDebt);

  const actualPairDebt = [...new Set(metrics.inlinePairHeightMismatches)].sort();
  const expectedPairDebt = [...new Set(options?.knownInlinePairDebt ?? [])].sort();
  expect(
    actualPairDebt,
    `同行输入控件与相邻按钮高度不一致（新增须修复，已修复须移除 knownInlinePairDebt）：${JSON.stringify(actualPairDebt)}`,
  ).toEqual(expectedPairDebt);

  const actualFramedDebt = [...new Set(metrics.framedButtonHeightIssues.map((i) => i.label))].sort();
  const expectedFramedDebt = [...new Set(options?.knownFramedButtonDebt ?? [])].sort();
  expect(
    actualFramedDebt,
    `跨区实框/实心页面级按钮高度未统一为 ${expectedHeight}px（新增违规须修复，已修复存量须移除 knownFramedButtonDebt）：${JSON.stringify(metrics.framedButtonHeightIssues)}`,
  ).toEqual(expectedFramedDebt);

  const actualGapDebt = [...new Set(metrics.sectionHeaderGapIssues.map((i) => i.title))].sort();
  const expectedGapDebt = [...new Set(options?.knownSectionHeaderGapDebt ?? [])].sort();
  expect(
    actualGapDebt,
    `同作用域分组头到内容体间距偏离 8px（新增违规须修复，已修复存量须移除 knownSectionHeaderGapDebt）：${JSON.stringify(metrics.sectionHeaderGapIssues)}`,
  ).toEqual(expectedGapDebt);
  return metrics;
}

export async function assertSidebarWidth(nav: Locator, expectedWidthPx = 220): Promise<number> {
  const box = await nav.boundingBox();
  expect(box).not.toBeNull();
  const width = box?.width ?? 0;
  expect(Math.abs(width - expectedWidthPx)).toBeLessThanOrEqual(1);
  return width;
}

export interface WorkbenchOverflowMetrics {
  documentOverflow: number;
  sheetOverflow: number;
  chatOverflow: number;
  closeTop: number | null;
  closeRightGap: number | null;
}

/** 测量整窗、可见主工作面与中栏滚动容器的横向溢出及 Windows 关闭键贴角几何（ADR-0026）。 */
export async function measureWorkbenchOverflow(page: Page): Promise<WorkbenchOverflowMetrics> {
  return page.evaluate(() => {
    const doc = document.documentElement;
    const sheets = [...document.querySelectorAll("[data-canvas-sheet]")].filter((el) => {
      const rect = el.getBoundingClientRect();
      return rect.width > 0 && rect.height > 0;
    });
    const sheet = sheets[0];
    if (!sheet) {
      throw new Error("未找到可见的 [data-canvas-sheet]");
    }
    const scroller = sheet.querySelector("[data-canvas-scroll]");
    const visibleCloseBtns = [...document.querySelectorAll('button[aria-label="关闭"]')].filter((el) => {
      const rect = el.getBoundingClientRect();
      return rect.width > 0 && rect.height > 0;
    });
    const closeBtn = visibleCloseBtns[0];
    const closeRect = closeBtn?.getBoundingClientRect();
    return {
      documentOverflow: doc.scrollWidth - doc.clientWidth,
      sheetOverflow: sheet.scrollWidth - sheet.clientWidth,
      chatOverflow: scroller ? scroller.scrollWidth - scroller.clientWidth : 0,
      closeTop: closeRect ? closeRect.top : null,
      closeRightGap: closeRect ? window.innerWidth - closeRect.right : null,
    };
  });
}

export async function assertNoWorkbenchHorizontalOverflow(
  page: Page,
  options?: { expectWindowsCloseFlush?: boolean },
): Promise<WorkbenchOverflowMetrics> {
  const metrics = await measureWorkbenchOverflow(page);
  expect(metrics.documentOverflow).toBeLessThanOrEqual(1);
  expect(metrics.sheetOverflow).toBeLessThanOrEqual(1);
  expect(metrics.chatOverflow).toBeLessThanOrEqual(1);
  if (options?.expectWindowsCloseFlush) {
    expect(metrics.closeTop).not.toBeNull();
    expect(metrics.closeRightGap).not.toBeNull();
    expect(metrics.closeTop ?? 999).toBeLessThanOrEqual(0.5);
    expect(metrics.closeRightGap ?? 999).toBeLessThanOrEqual(0.5);
  }
  return metrics;
}
