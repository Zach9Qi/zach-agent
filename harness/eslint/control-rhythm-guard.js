// control-rhythm-guard（G-15 / H-069 / H-070）：
// 机械守卫控件尺寸档位、宽度体系与横向按钮高度节奏：
// 1) missingButtonSize：来自 src/lib/ui/button 的 <Button> 须显式传 size 档位（圆形悬浮钮 rounded-full 与窗口三键 rounded-none 除外）；
// 2) buttonSizeOverride：已传 size（或含属性展开）的 <Button> / <SegmentedControl> 禁止通过 className 覆写高度/纵向内边距/字号；
// 3) magicControlWidth：禁止在受控输入/选择/搜索原语外层套单子魔法宽度包装盒（如 max-w-[260px]），宽度须走 CONTROL_WIDTH_CLASS 档位或流式填满；
// 4) siblingButtonSizeMismatch：同横向 flex 容器或 SettingsGroup/SettingsSection action 槽内并排 <Button> 须处于同一高度桶（20/24/28/32px）；
// 5) sectionActionButtonSize：SettingsGroup/SettingsSection action 槽内实框/实心 <Button>（outline/ink/destructive）须使用 size="md"（32px）。
// 存量违规登记在 harness/arch-baseline.json#control_rhythm 棘轮只减不增，任何新增违规立即阻断。
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import {
  collectDirectButtonBranches,
  collectDirectButtonBranchesFromChildren,
  collectSingleChildWrappers,
  collectSubtreeButtons,
  getClassTokens,
  getJsxAttr,
  inspectSizeProp,
  isHorizontalFlexContainer,
  isSpecialButtonGeometry,
  readStaticStringAttr,
  stripVariantAndImportant,
} from "./control-rhythm-helpers.js";

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const BASELINE_PATH = path.join(REPO_ROOT, "harness", "arch-baseline.json");
const DOC = "docs/design/anti-patterns.md 第 1 节与 docs/quality/mechanical-guards.md（G-15）";

const BUTTON_MODULE = "src/lib/ui/button";
const SEGMENTED_MODULE = "src/lib/ui/segmented-control";
const SETTINGS_GROUP_MODULE = "src/shared/settings-group";
const SETTINGS_GROUP_EXPORTS = new Set(["SettingsGroup", "SettingsSection"]);
const CONTROLLED_INPUT_MODULES = new Map([
  ["src/lib/ui/search-field", new Set(["SearchField"])],
  ["src/lib/ui/select", new Set(["Select"])],
  ["src/lib/ui/text-field", new Set(["TextField", "FieldCluster"])],
  ["src/features/settings/DefaultModelPicker", new Set(["DefaultModelPicker"])],
]);

// Button 6 档标准 size 对应的物理高度桶（px）：同桶内允许文本按钮与图标按钮并排。
const BUTTON_SIZE_HEIGHT_BUCKET = new Map([
  ["icon-xs", 20],
  ["xs", 24],
  ["icon-sm", 24],
  ["sm", 28],
  ["icon-md", 28],
  ["md", 32],
]);

// 设置分组头 action 槽内强制 size="md"（32px）的实框/实心按钮变体（缺省 variant 为 plain，允许 sm）。
const SOLID_BUTTON_VARIANTS = new Set(["outline", "ink", "destructive"]);

// 已声明 size（或透传展开）的 <Button> / <SegmentedControl> 禁止通过 className 覆盖高度、纵向内边距或字号档位。
const SIZE_OVERRIDE_CLASS =
  /^(?:(?:h|min-h|max-h|size)-(?:\d|\[|px$|full$|auto$|fit$|min$|max$|screen$|svh$|dvh$|lvh$)|(?:p|py|pt|pb)-(?:\d|\[|px$)|text-(?:meta|ui|body|heading|title|code)$)/;

// 单子包裹受控输入/选择/搜索框的容器禁止手写非档位宽度；放行 w-full / w-auto / max-w-full / min-w-0 与 CONTROL_WIDTH_CLASS（w-60 / w-24）。
const WIDTH_CLASS = /^(?:w|min-w|max-w)-/;
const ALLOWED_WRAPPER_WIDTH = new Set(["w-full", "w-auto", "w-60", "w-24", "max-w-full", "min-w-0"]);

/** @typedef {{ type: string, [key: string]: any }} AnyNode */
/** @typedef {{ node: AnyNode, messageId: string, data: Record<string, string> }} Violation */

/** @returns {Record<string, number>} */
function loadDefaultControlRhythmBaseline() {
  try {
    const raw = JSON.parse(readFileSync(BASELINE_PATH, "utf8"));
    return raw && typeof raw.control_rhythm === "object" && raw.control_rhythm ? raw.control_rhythm : {};
  } catch {
    return {};
  }
}

const DEFAULT_BASELINE = loadDefaultControlRhythmBaseline();

function normalizeRepoRelPath(/** @type {string} */ filename) {
  const norm = filename.replaceAll("\\", "/");
  const rootNorm = REPO_ROOT.replaceAll("\\", "/").replace(/\/$/, "");
  if (norm.toLowerCase().startsWith(`${rootNorm.toLowerCase()}/`)) return norm.slice(rootNorm.length + 1);
  return norm.replace(/^\.?\//, "");
}

/** 将 import 源路径解析为相对仓库根且不含扩展名的 posix 路径（支持 @/ 别名与相对路径）。 */
function resolveImportModulePath(/** @type {string} */ importerRelPath, /** @type {string} */ source) {
  let target;
  if (source.startsWith("@/")) target = `src/${source.slice(2)}`;
  else if (source.startsWith(".")) target = path.posix.normalize(path.posix.join(path.posix.dirname(importerRelPath), source));
  else return null;
  return target.replace(/\.(?:[cm]?[jt]sx?)$/, "");
}

/**
 * 在同横向动作条的各互斥渲染分支中查找首个不同高度桶的并排 Button 组合。
 * @param {AnyNode[][]} branches
 * @param {any} sourceCode
 */
function findSiblingSizeMismatch(branches, sourceCode) {
  for (const buttons of branches) {
    /** @type {{ size: string, height: number } | null} */
    let first = null;
    for (const opening of buttons) {
      if (isSpecialButtonGeometry(opening, sourceCode)) continue;
      const sizeProp = readStaticStringAttr(opening, "size", sourceCode);
      if (sizeProp.state !== "static") continue;
      const height = BUTTON_SIZE_HEIGHT_BUCKET.get(sizeProp.value);
      if (height === undefined) continue;
      if (!first) {
        first = { size: sizeProp.value, height };
        continue;
      }
      if (height !== first.height) {
        return {
          node: opening.name,
          first: `${first.size}(${first.height}px)`,
          second: `${sizeProp.value}(${height}px)`,
        };
      }
    }
  }
  return null;
}

/**
 * 校验 SettingsGroup / SettingsSection 的 action 属性槽（规则 4 场景 2 + 规则 5）。
 * @param {AnyNode} actionValue
 * @param {string} containerName
 * @param {Set<string>} buttonLocalNames
 * @param {any} sourceCode
 * @param {Set<AnyNode>} reportedActionButtons
 * @param {Violation[]} violations
 */
function checkSectionActionSlot(
  actionValue,
  containerName,
  buttonLocalNames,
  sourceCode,
  reportedActionButtons,
  violations,
) {
  const actionBranches = collectDirectButtonBranches(actionValue, buttonLocalNames, sourceCode, new Set());
  const mismatch = findSiblingSizeMismatch(actionBranches, sourceCode);
  if (mismatch) {
    violations.push({
      node: mismatch.node,
      messageId: "siblingButtonSizeMismatch",
      data: { first: mismatch.first, second: mismatch.second },
    });
  }

  /** @type {AnyNode[]} */
  const subtreeButtons = [];
  collectSubtreeButtons(actionValue, buttonLocalNames, sourceCode, new Set(), subtreeButtons);
  for (const btnOpening of subtreeButtons) {
    if (reportedActionButtons.has(btnOpening)) continue;
    if (isSpecialButtonGeometry(btnOpening, sourceCode)) continue;
    const variantProp = readStaticStringAttr(btnOpening, "variant", sourceCode);
    const effectiveVariant =
      variantProp.state === "missing" ? "plain" : variantProp.state === "static" ? variantProp.value : null;
    if (!effectiveVariant || !SOLID_BUTTON_VARIANTS.has(effectiveVariant)) continue;

    const sizeProp = readStaticStringAttr(btnOpening, "size", sourceCode);
    if (sizeProp.state !== "static" || sizeProp.value === "md") continue;

    reportedActionButtons.add(btnOpening);
    const height = BUTTON_SIZE_HEIGHT_BUCKET.get(sizeProp.value);
    violations.push({
      node: btnOpening.name,
      messageId: "sectionActionButtonSize",
      data: {
        container: containerName,
        variant: effectiveVariant,
        size: sizeProp.value,
        heightNote: height === undefined ? "" : `（${height}px）`,
      },
    });
  }
}

/** @type {import("eslint").Rule.RuleModule} */
export const controlRhythmRule = {
  meta: {
    type: "problem",
    docs: {
      description: "守卫 Button 尺寸档位、受控输入宽度体系、同横向条并排按钮等高与设置分组头实框按钮 md 规范（G-15）",
    },
    schema: [
      {
        type: "object",
        properties: {
          baseline: {
            type: "object",
            additionalProperties: { type: "integer", minimum: 0 },
          },
        },
        additionalProperties: false,
      },
    ],
    messages: {
      missingButtonSize: `Button 必须显式传入 size 档位（xs / sm / md / icon-xs / icon-sm / icon-md），禁止省略后靠 className 手写高度（圆形悬浮钮 rounded-full 与窗口三键 rounded-none 除外）{{budgetNote}}，见 ${DOC}`,
      buttonSizeOverride: `<{{component}}> 已走尺寸档位，禁止在 className 中覆写高度/纵向内边距/字号（命中 "{{tokens}}"），请直接切换对应 size 档位{{budgetNote}}，见 ${DOC}`,
      magicControlWidth: `受控输入/选择/搜索组件 <{{component}}> 外层容器禁止手写非档位魔法宽度 "{{tokens}}"：请改用 CONTROL_WIDTH_CLASS（w-60 field / w-24 compact / w-full fill）或流式布局{{budgetNote}}，见 ${DOC}`,
      siblingButtonSizeMismatch: `同横向动作条内并排 Button 高度档位不一致（{{first}} 与 {{second}}），请统一同排按钮高度桶（20/24/28/32px）{{budgetNote}}，见 ${DOC}`,
      sectionActionButtonSize: `<{{container}}> 的 action 槽内实框/实心 Button（variant="{{variant}}"）须使用 size="md"（32px），当前为 size="{{size}}"{{heightNote}}{{budgetNote}}，见 ${DOC}`,
    },
  },
  create(context) {
    const options = context.options[0] ?? {};
    const baseline = options.baseline ?? DEFAULT_BASELINE;
    const relPath = normalizeRepoRelPath(context.filename ?? "");
    const sourceCode = context.sourceCode;

    /** @type {Set<string>} */
    const buttonLocalNames = new Set();
    /** @type {Set<string>} */
    const segmentedLocalNames = new Set();
    /** @type {Map<string, string>} */
    const settingsGroupLocalNames = new Map();
    /** @type {Map<string, string>} */
    const controlledInputLocalNames = new Map();

    /** @type {AnyNode[]} */
    const candidateOpenings = [];

    return {
      ImportDeclaration(/** @type {AnyNode} */ node) {
        if (node.importKind === "type") return;
        const source = node.source?.value;
        if (typeof source !== "string") return;
        const resolved = resolveImportModulePath(relPath, source);
        if (!resolved) return;

        for (const spec of node.specifiers ?? []) {
          if (spec.type !== "ImportSpecifier" || spec.importKind === "type") continue;
          const imported = spec.imported?.name ?? spec.imported?.value;
          const local = spec.local?.name;
          if (typeof imported !== "string" || typeof local !== "string") continue;

          if (resolved === BUTTON_MODULE && imported === "Button") {
            buttonLocalNames.add(local);
          } else if (resolved === SEGMENTED_MODULE && imported === "SegmentedControl") {
            segmentedLocalNames.add(local);
          } else if (resolved === SETTINGS_GROUP_MODULE && SETTINGS_GROUP_EXPORTS.has(imported)) {
            settingsGroupLocalNames.set(local, imported);
          } else {
            const allowedExports = CONTROLLED_INPUT_MODULES.get(resolved);
            if (allowedExports?.has(imported)) controlledInputLocalNames.set(local, imported);
          }
        }
      },

      JSXOpeningElement(/** @type {AnyNode} */ opening) {
        candidateOpenings.push(opening);
      },

      "Program:exit"() {
        /** @type {Violation[]} */
        const violations = [];
        /** @type {Set<AnyNode>} */
        const reportedWrappers = new Set();
        /** @type {Set<AnyNode>} */
        const reportedActionButtons = new Set();

        for (const opening of candidateOpenings) {
          const tag = opening.name?.type === "JSXIdentifier" ? opening.name.name : null;

          if (tag && buttonLocalNames.has(tag)) {
            const { hasSpread, hasDefinedSize } = inspectSizeProp(opening);
            if (isSpecialButtonGeometry(opening, sourceCode)) continue;
            if (!hasDefinedSize && !hasSpread) {
              violations.push({ node: opening.name, messageId: "missingButtonSize", data: {} });
              continue;
            }

            // 已显式传 size 或经 {...props} 透传时，仍须拦截 className 覆写高度/纵向内边距/字号。
            const allTokens = getClassTokens(opening, sourceCode, false);
            const badOverrides = allTokens.filter((tok) => SIZE_OVERRIDE_CLASS.test(stripVariantAndImportant(tok).base));
            if (badOverrides.length > 0) {
              violations.push({
                node: opening.name,
                messageId: "buttonSizeOverride",
                data: { component: "Button", tokens: [...new Set(badOverrides)].join(" ") },
              });
            }
            continue;
          }

          if (tag && segmentedLocalNames.has(tag)) {
            const allTokens = getClassTokens(opening, sourceCode, false);
            const badOverrides = allTokens.filter((tok) => SIZE_OVERRIDE_CLASS.test(stripVariantAndImportant(tok).base));
            if (badOverrides.length > 0) {
              violations.push({
                node: opening.name,
                messageId: "buttonSizeOverride",
                data: { component: "SegmentedControl", tokens: [...new Set(badOverrides)].join(" ") },
              });
              continue;
            }
            const badSelfWidths = allTokens.filter((tok) => {
              const { base } = stripVariantAndImportant(tok);
              return WIDTH_CLASS.test(base) && !ALLOWED_WRAPPER_WIDTH.has(base);
            });
            if (badSelfWidths.length > 0) {
              violations.push({
                node: opening.name,
                messageId: "magicControlWidth",
                data: { component: "SegmentedControl", tokens: [...new Set(badSelfWidths)].join(" ") },
              });
            }
            continue;
          }

          const canonicalInputName = tag ? controlledInputLocalNames.get(tag) : undefined;
          if (canonicalInputName) {
            for (const wrapperEl of collectSingleChildWrappers(opening.parent)) {
              if (reportedWrappers.has(wrapperEl)) continue;
              const parentTokens = getClassTokens(wrapperEl.openingElement, sourceCode, false);
              const badWidths = parentTokens.filter((tok) => {
                const { base } = stripVariantAndImportant(tok);
                return WIDTH_CLASS.test(base) && !ALLOWED_WRAPPER_WIDTH.has(base);
              });
              if (badWidths.length > 0) {
                reportedWrappers.add(wrapperEl);
                violations.push({
                  node: wrapperEl.openingElement,
                  messageId: "magicControlWidth",
                  data: { component: canonicalInputName, tokens: [...new Set(badWidths)].join(" ") },
                });
              }
            }
          }

          const canonicalGroupName = tag ? settingsGroupLocalNames.get(tag) : undefined;
          if (canonicalGroupName && buttonLocalNames.size > 0) {
            const actionAttr = getJsxAttr(opening, "action");
            if (actionAttr?.value) {
              checkSectionActionSlot(
                actionAttr.value,
                canonicalGroupName,
                buttonLocalNames,
                sourceCode,
                reportedActionButtons,
                violations,
              );
            }
          }

          if (
            buttonLocalNames.size > 0 &&
            opening.parent?.type === "JSXElement" &&
            (opening.parent.children?.length ?? 0) > 0 &&
            isHorizontalFlexContainer(opening, sourceCode)
          ) {
            const branches = collectDirectButtonBranchesFromChildren(
              opening.parent.children,
              buttonLocalNames,
              sourceCode,
              new Set(),
            );
            const mismatch = findSiblingSizeMismatch(branches, sourceCode);
            if (mismatch) {
              violations.push({
                node: mismatch.node,
                messageId: "siblingButtonSizeMismatch",
                data: { first: mismatch.first, second: mismatch.second },
              });
            }
          }
        }

        const limit = Object.prototype.hasOwnProperty.call(baseline, relPath) ? Number(baseline[relPath]) : 0;
        if (violations.length <= limit) return;
        const budgetNote =
          limit > 0 ? `（当前文件共 ${violations.length} 处，基线上限 ${limit}，禁止新增）` : "";
        for (const item of violations) {
          context.report({ node: item.node, messageId: item.messageId, data: { ...item.data, budgetNote } });
        }
      },
    };
  },
};
