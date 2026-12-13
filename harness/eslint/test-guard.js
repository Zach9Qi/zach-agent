// test-guard：防止测试代码回退为脆弱选择器、?raw 源码正则扫描及 E2E 琐碎非布局样式断言。
// 规则边界见 docs/quality/testing-strategy.md 与 mechanical-guards.md，正反样例锁在 src/test/test-guard.test.ts。
import path from "node:path";
import { fileURLToPath } from "node:url";

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");

const DOM_SELECTOR_METHODS = new Set(["querySelector", "querySelectorAll", "closest", "matches"]);
const DATA_ATTR_METHODS = new Set(["getAttribute", "toHaveAttribute"]);
const ALLOWED_CLASS_SELECTORS = new Set([
  "hljs-keyword",
  "terminal-xterm-host",
  "xterm-helper-textarea",
]);
const ALLOWED_DATA_ATTRS = new Set([
  "data-testid",
  "data-design-specimen",
  "data-canvas-sheet",
  "data-canvas-scroll",
  "data-workbench-chat",
  "data-right-pane",
  "data-right-pane-dock",
  "data-right-pane-module",
  "data-tauri-drag-region",
  "data-session-id",
  "data-terminal-shell-icon",
  "data-terminal-footer",
  "data-scrolling",
  "data-active",
]);
const ALLOWED_RAW_CSS_FILES = new Set([
  "src/test/design-tokens.test.ts",
  "src/test/frontend-hygiene.test.ts",
]);
const TRIVIAL_CSS_PROPS = new Set([
  "cursor",
  "pointer-events",
  "pointerevents",
  "user-select",
  "userselect",
  "caret-color",
  "caretcolor",
  "outline-style",
  "outlinestyle",
]);

/** @typedef {{ type: string, [key: string]: any }} AnyNode */

function normalizeRepoRelPath(/** @type {string} */ filename) {
  const norm = filename.replaceAll("\\", "/");
  const rootNorm = REPO_ROOT.replaceAll("\\", "/").replace(/\/$/, "");
  if (norm.toLowerCase().startsWith(`${rootNorm.toLowerCase()}/`)) {
    return norm.slice(rootNorm.length + 1);
  }
  return norm.replace(/^\.?\//, "");
}

function staticStringValue(/** @type {AnyNode | null | undefined} */ node) {
  if (!node) return null;
  if (node.type === "Literal" && typeof node.value === "string") return node.value;
  if (node.type === "TemplateLiteral") {
    return node.quasis.map((/** @type {AnyNode} */ q) => q.value?.cooked ?? q.value?.raw ?? "").join("__EXPR__");
  }
  return null;
}

function memberMethodName(/** @type {AnyNode | null | undefined} */ callee) {
  if (!callee || callee.type !== "MemberExpression" || callee.computed) return null;
  return callee.property?.type === "Identifier" ? callee.property.name : null;
}

function propertyKeyName(/** @type {AnyNode} */ prop) {
  if (!prop || prop.type !== "Property" || prop.computed) return null;
  if (prop.key?.type === "Identifier") return prop.key.name;
  if (prop.key?.type === "Literal" && typeof prop.key.value === "string") return prop.key.value;
  return null;
}

const noBrittleSelectorsRule = {
  meta: {
    type: "problem",
    docs: { description: "禁止组件测试使用脆弱 CSS 类选择器或非白名单 data-* 属性探针" },
    schema: [],
    messages: {
      brittleClass: "组件测试禁止用 CSS 类选择器 `.{{cls}}` 断言内部实现，请改用 role/label/text 或白名单语义探针。",
      brittleDataAttr: "组件测试禁止用非白名单属性 `{{attr}}` 断言内部节点，请改用可访问性查询或 data-testid。",
    },
  },
  create(/** @type {any} */ context) {
    return {
      CallExpression(/** @type {AnyNode} */ node) {
        const method = memberMethodName(node.callee);
        if (!method || !Array.isArray(node.arguments) || node.arguments.length === 0) return;

        if (DOM_SELECTOR_METHODS.has(method)) {
          const selector = staticStringValue(node.arguments[0]);
          if (!selector) return;

          for (const m of selector.matchAll(/\[\s*(data-[a-zA-Z0-9_-]+)/g)) {
            const attr = m[1];
            if (attr && !ALLOWED_DATA_ATTRS.has(attr)) {
              context.report({ node: node.arguments[0], messageId: "brittleDataAttr", data: { attr } });
            }
          }

          const withoutAttrs = selector.replace(/\[[^\]]*\]/g, " ");
          for (const m of withoutAttrs.matchAll(/(?<!\\)\.([a-zA-Z_-][a-zA-Z0-9_-]*)/g)) {
            const cls = m[1];
            if (cls && !ALLOWED_CLASS_SELECTORS.has(cls)) {
              context.report({ node: node.arguments[0], messageId: "brittleClass", data: { cls } });
            }
          }
          return;
        }

        if (DATA_ATTR_METHODS.has(method)) {
          const attr = staticStringValue(node.arguments[0]);
          if (attr && attr.startsWith("data-") && !ALLOWED_DATA_ATTRS.has(attr)) {
            context.report({ node: node.arguments[0], messageId: "brittleDataAttr", data: { attr } });
          }
        }
      },
    };
  },
};

function isRawGlobOptions(/** @type {AnyNode | null | undefined} */ optsNode) {
  if (!optsNode || optsNode.type !== "ObjectExpression" || !Array.isArray(optsNode.properties)) return false;
  return optsNode.properties.some((prop) => {
    const key = propertyKeyName(prop);
    const val = prop.type === "Property" ? staticStringValue(prop.value) : null;
    if (key === "query" && (val === "?raw" || val === "raw")) return true;
    return key === "as" && val === "raw";
  });
}

function collectPatternStrings(/** @type {AnyNode | null | undefined} */ arg) {
  if (!arg) return null;
  const single = staticStringValue(arg);
  if (single !== null) return [single];
  if (arg.type !== "ArrayExpression" || !Array.isArray(arg.elements)) return null;
  const items = [];
  for (const el of arg.elements) {
    const s = staticStringValue(el);
    if (s === null) return null;
    items.push(s);
  }
  return items;
}

const noRawGlobSourceScanRule = {
  meta: {
    type: "problem",
    docs: { description: "禁止在 src/test/ 新增 import.meta.glob(?raw) 源码文本扫描测试" },
    schema: [],
    messages: {
      rawGlobSource:
        "src/test/ 禁止新增 `?raw` 文本正则扫描式测试（样式 Token 校验例外仅限白名单 CSS 文件），静态守卫请接入 ESLint 或 harness/bin/。",
    },
  },
  create(/** @type {any} */ context) {
    const relPath = normalizeRepoRelPath(context.filename ?? "");
    return {
      CallExpression(/** @type {AnyNode} */ node) {
        if (
          node.callee?.type !== "MemberExpression" ||
          node.callee.computed ||
          node.callee.property?.type !== "Identifier" ||
          node.callee.property.name !== "glob" ||
          node.callee.object?.type !== "MetaProperty" ||
          node.callee.object.meta?.name !== "import" ||
          node.callee.object.property?.name !== "meta"
        ) {
          return;
        }
        if (!Array.isArray(node.arguments) || !isRawGlobOptions(node.arguments[1])) return;
        const patterns = collectPatternStrings(node.arguments[0]);
        const allCss = Boolean(patterns && patterns.length > 0 && patterns.every((p) => p.endsWith(".css")));
        if (!ALLOWED_RAW_CSS_FILES.has(relPath) || !allCss) {
          context.report({ node, messageId: "rawGlobSource" });
        }
      },
    };
  },
};

function isGetComputedStyleCall(/** @type {AnyNode | null | undefined} */ node) {
  if (!node || node.type !== "CallExpression") return false;
  if (node.callee?.type === "Identifier" && node.callee.name === "getComputedStyle") return true;
  return (
    node.callee?.type === "MemberExpression" &&
    !node.callee.computed &&
    node.callee.object?.type === "Identifier" &&
    node.callee.object.name === "window" &&
    node.callee.property?.type === "Identifier" &&
    node.callee.property.name === "getComputedStyle"
  );
}

const noTrivialE2eCssRule = {
  meta: {
    type: "problem",
    docs: { description: "禁止 e2e/*.spec.ts 断言非物理布局的琐碎 CSS 属性" },
    schema: [],
    messages: {
      trivialCss: "E2E 禁止断言非物理布局的琐碎样式 `{{prop}}`，仅校验真实几何、滚动或主题对比度。",
    },
  },
  create(/** @type {any} */ context) {
    return {
      CallExpression(/** @type {AnyNode} */ node) {
        const method = memberMethodName(node.callee);
        if (method === "toHaveCSS") {
          const prop = staticStringValue(node.arguments?.[0]);
          if (prop && TRIVIAL_CSS_PROPS.has(prop.toLowerCase())) {
            context.report({ node: node.arguments[0], messageId: "trivialCss", data: { prop } });
          }
          return;
        }
        if (
          method === "getPropertyValue" &&
          node.callee?.type === "MemberExpression" &&
          isGetComputedStyleCall(node.callee.object)
        ) {
          const prop = staticStringValue(node.arguments?.[0]);
          if (prop && TRIVIAL_CSS_PROPS.has(prop.toLowerCase())) {
            context.report({ node: node.arguments[0], messageId: "trivialCss", data: { prop } });
          }
        }
      },
      MemberExpression(/** @type {AnyNode} */ node) {
        if (!isGetComputedStyleCall(node.object)) return;
        let prop = null;
        if (!node.computed && node.property?.type === "Identifier") {
          prop = node.property.name;
        } else if (node.computed) {
          prop = staticStringValue(node.property);
        }
        if (prop && TRIVIAL_CSS_PROPS.has(prop.toLowerCase())) {
          context.report({ node: node.property, messageId: "trivialCss", data: { prop } });
        }
      },
    };
  },
};

export default {
  meta: { name: "test-guard" },
  rules: {
    "no-brittle-selectors": noBrittleSelectorsRule,
    "no-raw-glob-source-scan": noRawGlobSourceScanRule,
    "no-trivial-e2e-css": noTrivialE2eCssRule,
  },
};
