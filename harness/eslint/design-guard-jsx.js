// design-guard JSX 结构扩展（H-036 / H-043 / H-060 / H-064）：
// 1) H-036：禁止在 bg-surface-sidebar 表面子树内直接使用 bg-danger-soft（除非经不透明表面隔断）；
// 2) H-060 / H-064：禁止在 bg-surface-sidebar / bg-terminal-bg / bg-surface-subtle 表面子树内同时使用 bg-accent-soft 与 text-accent（除非经 bg-surface-canvas / bg-surface-raised 隔断）；
// 3) H-043：挂 data-tauri-drag-region 的非交互容器内，非交互后代元素须同样挂 data-tauri-drag-region 或位于 pointer-events-none 子树内。

/** @typedef {{ type: string, [key: string]: any }} AnyNode */
/** @typedef {{ elements: AnyNode[], hasNonElementOutput: boolean }} RenderInspect */

const SIDEBAR_SURFACES = new Set(["bg-surface-sidebar"]);

const OPAQUE_NON_SIDEBAR_SURFACES = new Set([
  "bg-surface-canvas",
  "bg-surface-raised",
  "bg-surface-subtle",
]);

const DARK_ACCENT_SOFT_SURFACES = new Set([
  "bg-surface-sidebar",
  "bg-terminal-bg",
  "bg-surface-subtle",
]);

const OPAQUE_ACCENT_SOFT_SAFE_SURFACES = new Set([
  "bg-surface-canvas",
  "bg-surface-raised",
]);

const OPAQUE_ACCENT_TEXT_SELF_SURFACES = new Set([
  "bg-surface-canvas",
  "bg-surface-raised",
  "bg-accent-tint",
]);

const INTERACTIVE_HTML_TAGS = new Set([
  "button",
  "a",
  "input",
  "select",
  "textarea",
  "option",
  "summary",
  "details",
  "audio",
  "video",
  "iframe",
]);

const INTERACTIVE_ROLES = new Set([
  "button",
  "link",
  "tab",
  "menuitem",
  "menuitemcheckbox",
  "menuitemradio",
  "option",
  "switch",
  "checkbox",
  "radio",
  "combobox",
  "textbox",
  "searchbox",
  "slider",
  "spinbutton",
  "listbox",
  "menu",
  "menubar",
  "tablist",
  "treeitem",
]);

const INTERACTIVE_EVENT_ATTRS = new Set([
  "onClick",
  "onDoubleClick",
  "onMouseDown",
  "onPointerDown",
  "onKeyDown",
  "onKeyUp",
  "contentEditable",
]);

/** 从任意 JSX className 表达式中递归收集所有可能生效的静态类名字符串片段。 */
function collectClassStrings(
  /** @type {AnyNode | null | undefined} */ node,
  /** @type {Map<string, string[]>} */ constStrings,
  /** @type {string[]} */ out,
  /** @type {boolean} */ unconditionalOnly,
) {
  if (!node) return;
  if (node.type === "Literal" && typeof node.value === "string") {
    out.push(node.value);
    return;
  }
  if (node.type === "JSXExpressionContainer") {
    collectClassStrings(node.expression, constStrings, out, unconditionalOnly);
    return;
  }
  if (node.type === "TemplateLiteral") {
    for (const q of node.quasis ?? []) {
      if (typeof q?.value?.cooked === "string") out.push(q.value.cooked);
    }
    if (!unconditionalOnly) {
      for (const expr of node.expressions ?? []) {
        collectClassStrings(expr, constStrings, out, false);
      }
    }
    return;
  }
  if (node.type === "Identifier" && constStrings.has(node.name)) {
    out.push(...(constStrings.get(node.name) ?? []));
    return;
  }
  if (node.type === "TSAsExpression" || node.type === "TSSatisfiesExpression") {
    collectClassStrings(node.expression, constStrings, out, unconditionalOnly);
    return;
  }
  if (node.type === "CallExpression") {
    for (const arg of node.arguments ?? []) {
      collectClassStrings(arg, constStrings, out, unconditionalOnly);
    }
    return;
  }
  if (node.type === "ArrayExpression") {
    for (const el of node.elements ?? []) {
      collectClassStrings(el, constStrings, out, unconditionalOnly);
    }
    return;
  }
  if (node.type === "SpreadElement") {
    collectClassStrings(node.argument, constStrings, out, unconditionalOnly);
    return;
  }
  if (node.type === "ObjectExpression" && !unconditionalOnly) {
    for (const prop of node.properties ?? []) {
      if (prop.type === "Property") {
        if (!prop.computed && prop.key?.type === "Literal" && typeof prop.key.value === "string") {
          out.push(prop.key.value);
        }
        collectClassStrings(prop.value, constStrings, out, false);
      }
    }
    return;
  }
  if (!unconditionalOnly) {
    if (node.type === "ConditionalExpression") {
      collectClassStrings(node.consequent, constStrings, out, false);
      collectClassStrings(node.alternate, constStrings, out, false);
    } else if (node.type === "LogicalExpression") {
      collectClassStrings(node.left, constStrings, out, false);
      collectClassStrings(node.right, constStrings, out, false);
    }
  }
}

/** 读取 JSXOpeningElement 上 className / class 的类名 token 列表。 */
function getElementClassTokens(
  /** @type {AnyNode} */ opening,
  /** @type {Map<string, string[]>} */ constStrings,
  /** @type {boolean} */ unconditionalOnly,
) {
  /** @type {string[]} */
  const rawStrings = [];
  for (const attr of opening?.attributes ?? []) {
    if (attr.type !== "JSXAttribute") continue;
    const name = attr.name?.name;
    if (name !== "className" && name !== "class") continue;
    collectClassStrings(attr.value, constStrings, rawStrings, unconditionalOnly);
  }
  return rawStrings.flatMap((s) => s.split(/\s+/).filter(Boolean));
}

/** 判断 JSXOpeningElement 是否有效挂载了 data-tauri-drag-region（非 false / "false" / undefined / null）。 */
function hasDragRegionAttr(/** @type {AnyNode} */ opening) {
  for (const attr of opening?.attributes ?? []) {
    if (attr.type !== "JSXAttribute" || attr.name?.name !== "data-tauri-drag-region") continue;
    if (attr.value === null || attr.value === undefined) return true;
    if (attr.value.type === "Literal") {
      return attr.value.value !== false && attr.value.value !== "false" && attr.value.value !== null;
    }
    if (attr.value.type === "JSXExpressionContainer") {
      const expr = attr.value.expression;
      if (!expr) return false;
      if (expr.type === "Literal") {
        return expr.value !== false && expr.value !== "false" && expr.value !== null;
      }
      if (expr.type === "Identifier" && expr.name === "undefined") return false;
      return true;
    }
    return true;
  }
  return false;
}

/** 获取原生 HTML/SVG 小写标签名；自定义组件（大写开头或成员表达式）返回 null。 */
function nativeTagName(/** @type {AnyNode} */ opening) {
  if (opening?.name?.type !== "JSXIdentifier") return null;
  const name = opening.name.name;
  return typeof name === "string" && /^[a-z]/.test(name) ? name : null;
}

/** 判断元素是否为交互控件或自定义组件（遇到交互元素及其子树时不要求 data-tauri-drag-region）。 */
function isInteractiveOrCustomElement(/** @type {AnyNode} */ opening) {
  const tag = nativeTagName(opening);
  if (tag === null) return true;
  if (INTERACTIVE_HTML_TAGS.has(tag)) return true;
  for (const attr of opening?.attributes ?? []) {
    if (attr.type !== "JSXAttribute") continue;
    const name = attr.name?.name;
    if (!name) continue;
    if (INTERACTIVE_EVENT_ATTRS.has(name)) return true;
    if (name === "role") {
      const val =
        attr.value?.type === "Literal" && typeof attr.value.value === "string"
          ? attr.value.value
          : attr.value?.type === "JSXExpressionContainer" &&
              attr.value.expression?.type === "Literal" &&
              typeof attr.value.expression.value === "string"
            ? attr.value.expression.value
            : null;
      if (val && INTERACTIVE_ROLES.has(val.trim().toLowerCase())) return true;
    }
    if (name === "tabIndex") {
      const expr = attr.value?.type === "JSXExpressionContainer" ? attr.value.expression : attr.value;
      const isNegOne =
        (expr?.type === "Literal" && (expr.value === -1 || expr.value === "-1")) ||
        (expr?.type === "UnaryExpression" && expr.operator === "-" && expr.argument?.value === 1);
      if (!isNegOne) return true;
    }
  }
  return false;
}

/**
 * 提取表达式里的直接渲染分支节点（用于判断纯交互按钮组容器，如 TitleBar 窗口三键 div）。
 * @param {AnyNode | null | undefined} expr
 * @returns {RenderInspect}
 */
function collectRenderedExprElements(expr) {
  if (!expr) return { elements: [], hasNonElementOutput: false };
  if (expr.type === "JSXElement") return { elements: [expr], hasNonElementOutput: false };
  if (expr.type === "JSXFragment") {
    /** @type {AnyNode[]} */
    const elems = [];
    for (const child of expr.children ?? []) {
      const sub = inspectChild(child);
      if (sub.hasNonElementOutput) return { elements: [], hasNonElementOutput: true };
      elems.push(...sub.elements);
    }
    return { elements: elems, hasNonElementOutput: false };
  }
  if (expr.type === "LogicalExpression" && expr.operator === "&&") {
    return collectRenderedExprElements(expr.right);
  }
  if (expr.type === "ConditionalExpression") {
    const a = collectRenderedExprElements(expr.consequent);
    const b = collectRenderedExprElements(expr.alternate);
    return {
      elements: [...a.elements, ...b.elements],
      hasNonElementOutput: a.hasNonElementOutput || b.hasNonElementOutput,
    };
  }
  if (
    (expr.type === "Literal" && (expr.value === null || expr.value === false || expr.value === "")) ||
    (expr.type === "Identifier" && expr.name === "undefined")
  ) {
    return { elements: [], hasNonElementOutput: false };
  }
  return { elements: [], hasNonElementOutput: true };
}

/**
 * @param {AnyNode} child
 * @returns {RenderInspect}
 */
function inspectChild(child) {
  if (child.type === "JSXText") {
    return { elements: [], hasNonElementOutput: child.value.trim().length > 0 };
  }
  if (child.type === "JSXElement") {
    return { elements: [child], hasNonElementOutput: false };
  }
  if (child.type === "JSXExpressionContainer") {
    if (child.expression?.type === "JSXEmptyExpression") {
      return { elements: [], hasNonElementOutput: false };
    }
    return collectRenderedExprElements(child.expression);
  }
  return { elements: [], hasNonElementOutput: true };
}

/**
 * 纯交互控件组容器（无文本输出，且含至少一个子元素、全部子元素皆为交互控件/自定义组件），放行不要求挂 drag-region。
 * @param {AnyNode} jsxElement
 * @returns {boolean}
 */
function isPureInteractiveGroupWrapper(jsxElement) {
  const children = jsxElement?.children ?? [];
  /** @type {AnyNode[]} */
  const childElements = [];
  for (const child of children) {
    const info = inspectChild(child);
    if (info.hasNonElementOutput) return false;
    childElements.push(...info.elements);
  }
  if (childElements.length === 0) return false;
  return childElements.every(
    (el) => isInteractiveOrCustomElement(el.openingElement) || isPureInteractiveGroupWrapper(el),
  );
}

/** 向上收集从父 JSXElement 到根 JSXElement 的祖先链。 */
function jsxAncestors(/** @type {AnyNode} */ opening) {
  /** @type {AnyNode[]} */
  const ancestors = [];
  const selfEl = opening.parent?.type === "JSXElement" ? opening.parent : null;
  for (let cur = selfEl?.parent; cur; cur = cur.parent) {
    if (cur.type === "JSXElement" && cur.openingElement) {
      ancestors.push(cur);
    }
  }
  return { selfEl, ancestors };
}

/**
 * 在 design-guard 监听器中执行 H-036（侧栏禁用 bg-danger-soft）与 H-043（drag-region 非交互后代透传）。
 * @param {{
 *   parseClass: (token: string) => { base: string, hasVariant: boolean, hasModifier: boolean },
 *   report: (node: AnyNode, messageId: string, data?: Record<string, string>) => void,
 * }} deps
 */
export function createJsxStructureChecks({ parseClass, report }) {
  /** 同文件简单静态字符串常量表：全分支用于 H-036，无条件静态值用于 H-043，防止条件变量绕过 pointer-events-none 检查。 */
  /** @type {Map<string, string[]>} */
  const constAllStrings = new Map();
  /** @type {Map<string, string[]>} */
  const constUnconditionalStrings = new Map();

  function hasUnconditionalClass(/** @type {AnyNode} */ opening, /** @type {Set<string>} */ classSet) {
    return getElementClassTokens(opening, constUnconditionalStrings, true).some((tok) => {
      const parsed = parseClass(tok);
      return !parsed.hasVariant && !parsed.hasModifier && classSet.has(parsed.base);
    });
  }

  function hasUnconditionalPointerEventsNone(/** @type {AnyNode} */ opening) {
    return getElementClassTokens(opening, constUnconditionalStrings, true).some((tok) => {
      const parsed = parseClass(tok);
      return parsed.base === "pointer-events-none" && !parsed.hasVariant;
    });
  }

  function findDangerousSurface(
    /** @type {string[]} */ selfTokens,
    /** @type {AnyNode[]} */ ancestors,
    /** @type {Set<string>} */ targetSurfaces,
    /** @type {Set<string>} */ opaqueBreakSurfaces,
  ) {
    const selfHit = selfTokens.find((tok) => targetSurfaces.has(parseClass(tok).base));
    if (selfHit) return parseClass(selfHit).base;
    for (const anc of ancestors) {
      const ancTokens = getElementClassTokens(anc.openingElement, constAllStrings, false);
      const ancHit = ancTokens.find((tok) => targetSurfaces.has(parseClass(tok).base));
      if (ancHit) return parseClass(ancHit).base;
      if (hasUnconditionalClass(anc.openingElement, opaqueBreakSurfaces)) return null;
    }
    return null;
  }

  return {
    VariableDeclarator(/** @type {AnyNode} */ node) {
      if (node.id?.type !== "Identifier" || !node.init) return;
      /** @type {string[]} */
      const allCollected = [];
      collectClassStrings(node.init, constAllStrings, allCollected, false);
      if (allCollected.length > 0) constAllStrings.set(node.id.name, allCollected);

      /** @type {string[]} */
      const unconditionalCollected = [];
      collectClassStrings(node.init, constUnconditionalStrings, unconditionalCollected, true);
      if (unconditionalCollected.length > 0) {
        constUnconditionalStrings.set(node.id.name, unconditionalCollected);
      }
    },

    JSXOpeningElement(/** @type {AnyNode} */ opening) {
      const { selfEl, ancestors } = jsxAncestors(opening);

      // ---- H-036：bg-surface-sidebar 子树内禁止直接使用 bg-danger-soft ----
      const selfTokens = getElementClassTokens(opening, constAllStrings, false);
      const dangerToken = selfTokens.find((tok) => parseClass(tok).base === "bg-danger-soft");
      if (dangerToken) {
        const sidebarSurface = findDangerousSurface(
          selfTokens,
          ancestors,
          SIDEBAR_SURFACES,
          OPAQUE_NON_SIDEBAR_SURFACES,
        );
        if (sidebarSurface) {
          report(opening, "sidebarDangerSoft", { token: dangerToken });
        }
      }

      // ---- H-060 / H-064：bg-surface-sidebar / bg-terminal-bg / bg-surface-subtle 子树内禁止同时使用 bg-accent-soft 与 text-accent ----
      const softToken = selfTokens.find((tok) => parseClass(tok).base === "bg-accent-soft");
      const accentTextToken = selfTokens.find((tok) => parseClass(tok).base === "text-accent");
      if (softToken && accentTextToken) {
        const darkSurface = findDangerousSurface(
          selfTokens,
          ancestors,
          DARK_ACCENT_SOFT_SURFACES,
          OPAQUE_ACCENT_SOFT_SAFE_SURFACES,
        );
        if (darkSurface) {
          report(opening, "darkSurfaceAccentSoft", {
            surface: darkSurface,
            softToken,
            accentToken: accentTextToken,
          });
        }
      } else if (accentTextToken && !hasUnconditionalClass(opening, OPAQUE_ACCENT_TEXT_SELF_SURFACES)) {
        /** @type {string | null} */
        let inheritedSoftToken = null;
        for (const anc of ancestors) {
          const ancTokens = getElementClassTokens(anc.openingElement, constAllStrings, false);
          if (!inheritedSoftToken) {
            inheritedSoftToken = ancTokens.find((tok) => parseClass(tok).base === "bg-accent-soft") ?? null;
          }
          const ancSurface = ancTokens.find((tok) => DARK_ACCENT_SOFT_SURFACES.has(parseClass(tok).base));
          if (ancSurface) {
            if (inheritedSoftToken) {
              report(opening, "darkSurfaceAccentSoft", {
                surface: parseClass(ancSurface).base,
                softToken: inheritedSoftToken,
                accentToken: accentTextToken,
              });
            }
            break;
          }
          const ancHasSoft = ancTokens.some((tok) => parseClass(tok).base === "bg-accent-soft");
          if (!ancHasSoft && hasUnconditionalClass(anc.openingElement, OPAQUE_ACCENT_TEXT_SELF_SURFACES)) {
            break;
          }
        }
      }

      // ---- H-043：data-tauri-drag-region 非交互容器内，非交互后代须同步挂属性或处于 pointer-events-none 子树 ----
      const tag = nativeTagName(opening);
      if (!tag || !selfEl) return;
      if (hasDragRegionAttr(opening)) return;
      if (hasUnconditionalPointerEventsNone(opening)) return;
      if (isInteractiveOrCustomElement(opening)) return;
      if (isPureInteractiveGroupWrapper(selfEl)) return;

      for (const anc of ancestors) {
        const ancOpening = anc.openingElement;
        // 遇到交互控件或自定义组件：停止要求拖动属性（如 <Button> 内部的 <span> / <svg>）。
        if (isInteractiveOrCustomElement(ancOpening)) return;
        // 祖先无条件开启 pointer-events-none，鼠标事件会穿透至更外层的 drag-region，放行整棵子树。
        if (hasUnconditionalPointerEventsNone(ancOpening)) return;
        if (hasDragRegionAttr(ancOpening)) {
          report(opening.name, "missingDragRegion", { tag });
          return;
        }
      }
    },
  };
}
