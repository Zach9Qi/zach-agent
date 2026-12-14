import { transform as transformSvgr } from "@svgr/core";

const LUCIDE_ROOT_ATTR_RE =
  /\s(?:fill="none"|stroke="currentColor"|stroke-linecap="round"|stroke-linejoin="round"|stroke-width="2")(?=\s|\/?>)/g;
const LUCIDE_STROKE_WIDTH_RE = /\sstroke-width="2"(?=\s|\/?>)/g;
const NON_DOM_KEBAB_ATTR_RE = /\b(?!aria-|data-)([a-z]+)-([a-z][a-z0-9-]*)=/g;

function toCamelCaseAttr(_match: string, head: string, tail: string): string {
  return `${head}${tail.replace(/(^|-)([a-z0-9])/g, (_all, _dash, ch: string) => ch.toUpperCase())}=`;
}

// 把含 <defs> 内部 id（如 linearGradient）的图标改写为按实例 React.useId() 作用域化，
// 防止同页挂载多份同品牌图标且首个位于 hidden 容器时 url(#id) 或 href="#id" 解析到隐藏节点导致图标变空白。
export async function compileBrandIcon(svg: string): Promise<string> {
  const jsx = await transformSvgr(svg, {
    plugins: ["@svgr/plugin-jsx"],
    ref: true,
    titleProp: true,
  });
  const ids = [...new Set([...jsx.matchAll(/\bid="([^"]+)"/g)].map((m) => m[1] ?? ""))].filter(
    (id) =>
      id !== "" &&
      (jsx.includes(`url(#${id})`) ||
        jsx.includes(`href="#${id}"`) ||
        jsx.includes(`xlinkHref="#${id}"`)),
  );
  if (ids.length === 0) return jsx;

  let scoped = jsx
    .replace("}, ref) => <svg", "}, ref) => {\n  const __uid = React.useId();\n  return <svg")
    .replace("</svg>;", "</svg>;\n};");
  for (const id of ids) {
    const escaped = id.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    scoped = scoped
      .replace(new RegExp(`\\bid="${escaped}"`, "g"), `id={\`\${__uid}-${id}\`}`)
      .replace(new RegExp(`"url\\(#${escaped}\\)"`, "g"), `{\`url(#\${__uid}-${id})\`}`)
      .replace(
        new RegExp(`\\b(xlinkHref|href)="#${escaped}"`, "g"),
        `$1={\`#\${__uid}-${id}\`}`,
      );
  }
  return scoped;
}

// Lucide 图标含 <defs>/非常规语法回退 SVGR 时，仍保留 size / width / height 与 strokeWidth 根级透传能力。
async function compileLucideSvgrFallback(svg: string, icon: string): Promise<string> {
  const hasStrokeWidth = LUCIDE_STROKE_WIDTH_RE.test(svg);
  LUCIDE_STROKE_WIDTH_RE.lastIndex = 0;
  const normalizedSvg = hasStrokeWidth ? svg.replace(LUCIDE_STROKE_WIDTH_RE, "") : svg;
  let jsx = await compileBrandIcon(normalizedSvg);
  const extraProps = hasStrokeWidth
    ? "  size = 24,\n  width,\n  height,\n  strokeWidth = 2,\n"
    : "  size = 24,\n  width,\n  height,\n";
  jsx = jsx.replace("const SvgComponent = ({\n", `const SvgComponent = ({\n${extraProps}`);
  jsx = jsx.replace(
    /\bwidth="[^"]*"\s+height="[^"]*"/,
    hasStrokeWidth
      ? "width={width ?? size} height={height ?? size} strokeWidth={strokeWidth}"
      : "width={width ?? size} height={height ?? size}",
  );
  jsx = jsx.replace(
    "export default ForwardRef;",
    `ForwardRef.displayName = ${JSON.stringify(`Lucide(${icon})`)};\nexport default ForwardRef;`,
  );
  return jsx;
}

// @iconify-json/lucide 将默认描边/填充属性写在子元素（<g>/<path>）上且不含 <defs> 渐变：
// 构建期将其提升到根 <svg> 并支持 `size` / `strokeWidth` props 与 `className="fill-current"` 继承，
// 同时绕开 SVGR/Babel 转换以压降冷编译与 Vitest 启动开销；若含 <defs> 或非常规语法则走 SVGR 兜底并保持 size/strokeWidth 语义。
export async function compileLucideIcon(svg: string, icon: string): Promise<string> {
  const bodyMatch = /^<svg\b([^>]*)>([\s\S]*)<\/svg>\s*$/.exec(svg.trim());
  if (!bodyMatch) return compileLucideSvgrFallback(svg, icon);
  const [, rootAttrs = "", rawBody = ""] = bodyMatch;
  if (
    rawBody.includes("<defs") ||
    rawBody.includes("url(#") ||
    rawBody.includes('href="#') ||
    rawBody.includes("{") ||
    rawBody.includes("}") ||
    /\bclass=/.test(rawBody)
  ) {
    return compileLucideSvgrFallback(svg, icon);
  }
  const hasStroke = rawBody.includes('stroke="currentColor"');
  const viewBox = /\bviewBox="([^"]+)"/.exec(rootAttrs)?.[1] ?? "0 0 24 24";
  let body = rawBody.replace(LUCIDE_ROOT_ATTR_RE, "").trim();
  // 仅当整段 body 被单一无属性 <g>...</g> 包裹且内部无其他 <g> 时才剥除，避免破坏兄弟/嵌套分组。
  if (body.startsWith("<g>") && body.endsWith("</g>")) {
    const inner = body.slice(3, -4);
    if (!inner.includes("<g") && !inner.includes("</g>")) {
      body = inner;
    }
  }
  const jsxBody = body.replace(NON_DOM_KEBAB_ATTR_RE, toCamelCaseAttr);
  const displayName = JSON.stringify(`Lucide(${icon})`);
  const strokeLines = hasStroke
    ? [
        '      stroke="currentColor"',
        "      strokeWidth={strokeWidth}",
        '      strokeLinecap="round"',
        '      strokeLinejoin="round"',
      ]
    : [];
  const params = hasStroke
    ? "{ size = 24, width, height, strokeWidth = 2, title, ...props }"
    : "{ size = 24, width, height, title, ...props }";
  return [
    'import * as React from "react";',
    `const LucideIcon = React.forwardRef(function LucideIcon(${params}, ref) {`,
    "  return (",
    "    <svg",
    "      ref={ref}",
    '      xmlns="http://www.w3.org/2000/svg"',
    "      width={width ?? size}",
    "      height={height ?? size}",
    `      viewBox=${JSON.stringify(viewBox)}`,
    '      fill="none"',
    ...strokeLines,
    "      {...props}",
    "    >",
    "      {title ? <title>{title}</title> : null}",
    `      ${jsxBody}`,
    "    </svg>",
    "  );",
    "});",
    `LucideIcon.displayName = ${displayName};`,
    "export default LucideIcon;",
    "",
  ].join("\n");
}

export async function compileReactIcon(
  svg: string,
  collection: string,
  icon: string,
): Promise<string> {
  if (collection === "lucide") {
    return compileLucideIcon(svg, icon);
  }
  return compileBrandIcon(svg);
}
