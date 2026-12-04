import { Check, Copy, Square, SquareCheck } from "lucide-react";
import {
  createContext,
  useContext,
  useEffect,
  useRef,
  useState,
  type CSSProperties,
  type MouseEvent,
  type ReactNode,
} from "react";
import Markdown, { type Components, type ExtraProps } from "react-markdown";
import remarkGfm from "remark-gfm";

import { Button } from "@/lib/ui/button";
import { isExternalHttpUrl, openExternalUrl } from "@/services/opener";

type HastElement = NonNullable<ExtraProps["node"]>;
type HastChild = HastElement["children"][number];

// remark 语法树只用到 type/value/children 三个字段，按结构声明，不额外依赖 mdast 类型包。
interface MarkdownNode {
  type: string;
  value?: string;
  children?: MarkdownNode[];
}

const BLOCK_CONTAINERS = new Set(["root", "blockquote", "listItem", "footnoteDefinition"]);

// 原始 HTML 一律按字面文字显示（spec T-031“不做”：不接 rehype-raw）。块级 HTML 包成段落，
// 与 T-013 安全文本渲染时“看得到原文、不生成元素”的行为一致；行内 HTML 原位转成文本。
function remarkHtmlAsText() {
  function convert(node: MarkdownNode): void {
    if (!node.children) return;
    const asBlock = BLOCK_CONTAINERS.has(node.type);
    node.children = node.children.map((child) => {
      if (child.type !== "html") {
        convert(child);
        return child;
      }
      const text: MarkdownNode = { type: "text", value: child.value ?? "" };
      return asBlock ? { type: "paragraph", children: [text] } : text;
    });
  }
  return (tree: MarkdownNode) => {
    convert(tree);
  };
}

const REMARK_PLUGINS = [remarkGfm, remarkHtmlAsText];

function hastText(node: HastChild | HastElement): string {
  if (node.type === "text") return node.value;
  if (node.type === "element") return node.children.map(hastText).join("");
  return "";
}

function codeLanguage(code: HastElement | undefined): string | null {
  const className = code?.properties.className;
  if (!Array.isArray(className)) return null;
  for (const name of className) {
    const value = String(name);
    if (value.startsWith("language-")) return value.slice("language-".length);
  }
  return null;
}

const COPY_FEEDBACK_MS = 1500;

function CodeBlock({ language, code }: { language: string | null; code: string }) {
  const [copied, setCopied] = useState(false);
  const timerRef = useRef<number | null>(null);

  useEffect(
    () => () => {
      if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    },
    [],
  );

  async function handleCopy() {
    try {
      await navigator.clipboard.writeText(code);
    } catch {
      // 剪贴板不可用（非安全上下文或权限被拒）时保持原图标，不打断阅读。
      return;
    }
    setCopied(true);
    if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    timerRef.current = window.setTimeout(() => {
      timerRef.current = null;
      setCopied(false);
    }, COPY_FEEDBACK_MS);
  }

  return (
    <div className="min-w-0 rounded-md border border-hairline bg-surface-subtle">
      <div className="flex h-8 items-center justify-between gap-2 pr-1 pl-3">
        <span className="truncate text-meta text-fg-secondary">{language}</span>
        <Button
          aria-label={copied ? "已复制" : "复制代码"}
          className="size-7 shrink-0 rounded-xs"
          onClick={() => void handleCopy()}
        >
          {copied ? (
            <Check size={14} strokeWidth={1.6} aria-hidden />
          ) : (
            <Copy size={14} strokeWidth={1.6} aria-hidden />
          )}
        </Button>
      </div>
      <pre className="overflow-x-auto px-3 pb-3 font-mono text-code whitespace-pre text-fg">
        <code>{code}</code>
      </pre>
    </div>
  );
}

// 打开失败的提示由 MarkdownContent 统一显示；组件映射放在模块级保持引用稳定，
// 否则每次流式重渲染都会换掉组件类型，代码块的“已复制”状态会被重置。
const LinkFailureContext = createContext<(message: string | null) => void>(() => undefined);
const InsideLinkContext = createContext(false);

function ExternalLink({ href, children }: { href: string; children: ReactNode }) {
  const reportFailure = useContext(LinkFailureContext);

  function open(event: MouseEvent<HTMLAnchorElement>) {
    event.preventDefault();
    void openExternalUrl(href).then((result) => reportFailure(result.ok ? null : result.message));
  }

  return (
    <InsideLinkContext.Provider value>
      <a
        href={href}
        onClick={open}
        onAuxClick={(event) => {
          if (event.button === 1) open(event);
        }}
        className="rounded-xs text-accent hover:underline focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
      >
        {children}
      </a>
    </InsideLinkContext.Provider>
  );
}

function MarkdownImage({ src, alt }: { src: unknown; alt: string | undefined }) {
  const insideLink = useContext(InsideLinkContext);
  const label = alt ? `[图片] ${alt}` : "[图片]";
  // 不加载远程图片：渲染成链接文字；已经处在链接里时只留文字，避免 a 嵌套 a。
  if (!insideLink && typeof src === "string" && isExternalHttpUrl(src)) {
    return <ExternalLink href={src}>{label}</ExternalLink>;
  }
  return <>{label}</>;
}

function TaskCheckbox({ checked }: { checked: boolean }) {
  const Icon = checked ? SquareCheck : Square;
  return (
    <span
      role="checkbox"
      aria-checked={checked}
      aria-readonly="true"
      aria-label={checked ? "已完成" : "未完成"}
      className="mr-1.5 inline-flex align-middle text-fg-secondary"
    >
      <Icon size={14} strokeWidth={1.6} aria-hidden />
    </span>
  );
}

function alignClass(style: CSSProperties | undefined): string {
  switch (style?.textAlign) {
    case "center":
      return "text-center";
    case "right":
      return "text-right";
    default:
      return "text-left";
  }
}

function hasClass(className: string | undefined, name: string): boolean {
  return className?.split(/\s+/).includes(name) ?? false;
}

// 元素到 Token 的映射见 spec T-031 设计要点；只取 children 等必要字段，不把 node 等内部属性透传到 DOM。
const COMPONENTS: Components = {
  p: ({ children }) => <p className="text-body">{children}</p>,
  h1: ({ children }) => <h1 className="text-heading text-fg">{children}</h1>,
  h2: ({ children }) => <h2 className="text-heading text-fg">{children}</h2>,
  h3: ({ children }) => <h3 className="text-heading text-fg">{children}</h3>,
  h4: ({ children }) => <h4 className="text-body font-medium text-fg">{children}</h4>,
  h5: ({ children }) => <h5 className="text-body font-medium text-fg">{children}</h5>,
  h6: ({ children }) => <h6 className="text-body font-medium text-fg">{children}</h6>,
  ul: ({ className, children }) =>
    hasClass(className, "contains-task-list") ? (
      <ul className="space-y-1">{children}</ul>
    ) : (
      <ul className="list-disc space-y-1 pl-5">{children}</ul>
    ),
  ol: ({ start, children }) => (
    <ol start={start} className="list-decimal space-y-1 pl-5">
      {children}
    </ol>
  ),
  li: ({ className, children }) => (
    <li className={hasClass(className, "task-list-item") ? "list-none" : "pl-0.5"}>{children}</li>
  ),
  input: ({ type, checked }) => (type === "checkbox" ? <TaskCheckbox checked={Boolean(checked)} /> : null),
  blockquote: ({ children }) => (
    <blockquote className="space-y-3 border-l border-hairline pl-3 text-fg-secondary">{children}</blockquote>
  ),
  hr: () => <hr className="border-t border-hairline" />,
  code: ({ children }) => (
    <code className="rounded-xs bg-surface-subtle px-1 font-mono text-code">{children}</code>
  ),
  pre: ({ node }) => {
    const code = node?.children.find(
      (child): child is HastElement => child.type === "element" && child.tagName === "code",
    );
    // 围栏代码的 hast 文本末尾固定带一个换行，复制与显示都以去掉它后的原文为准。
    const text = code ? hastText(code).replace(/\n$/, "") : "";
    return <CodeBlock language={codeLanguage(code)} code={text} />;
  },
  a: ({ href, children }) =>
    isExternalHttpUrl(href) ? <ExternalLink href={href}>{children}</ExternalLink> : <>{children}</>,
  img: ({ src, alt }) => <MarkdownImage src={src} alt={alt} />,
  table: ({ children }) => (
    <div className="overflow-x-auto">
      <table className="w-full border-collapse">{children}</table>
    </div>
  ),
  th: ({ style, children }) => (
    <th className={`border-b border-hairline px-3 py-1.5 font-medium text-fg ${alignClass(style)}`}>
      {children}
    </th>
  ),
  td: ({ style, children }) => (
    <td className={`border-b border-hairline px-3 py-1.5 ${alignClass(style)}`}>{children}</td>
  ),
};

export interface MarkdownContentProps {
  content: string;
}

// 助手正文的 Markdown 纸面排版（patterns.md 第 3 节）。用户消息不走这里（spec T-031 Q1）。
export function MarkdownContent({ content }: MarkdownContentProps) {
  const [linkError, setLinkError] = useState<string | null>(null);

  return (
    <LinkFailureContext.Provider value={setLinkError}>
      <div className="space-y-3 break-words">
        <Markdown remarkPlugins={REMARK_PLUGINS} components={COMPONENTS}>
          {content}
        </Markdown>
        {linkError && (
          <p role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
            {linkError}
          </p>
        )}
      </div>
    </LinkFailureContext.Provider>
  );
}
