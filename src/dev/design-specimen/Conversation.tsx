import { Copy, RotateCcw } from "lucide-react";
import type { ReactNode } from "react";

import { Button } from "@/lib/ui/button";

import { ApprovalCard } from "./ApprovalCard";
import { DONE_STEPS, RUNNING_STEPS } from "./demo-data";
import { StepTimeline } from "./StepTimeline";

function UserMessage({ children }: { children: ReactNode }) {
  return (
    <div className="flex justify-end">
      <p className="max-w-[78%] rounded-lg border border-accent-border bg-accent-tint px-4 py-2.5 text-body text-fg">{children}</p>
    </div>
  );
}

function IconAction({ label, children }: { label: string; children: ReactNode }) {
  return (
    <Button aria-label={label} className="size-7">
      {children}
    </Button>
  );
}

const CODE = `fn load_plugin(path: &Path) -> Result<Plugin> {
    // dunce 在可能时去掉 UNC 前缀，libloading 才能接受该路径。
    let path = dunce::canonicalize(path)?;
    let lib = unsafe { Library::new(&path)? };
    Plugin::from_library(lib)
}`;

// 对话流实景：用户浅松石微染块右对齐，助手零气泡零头像直接铺在画布上（patterns.md 第 3 节）。
// 段落刻意放一长段中文和一长段英文，用来实测 1000px 工作列的行长。
export function Conversation() {
  return (
    <div className="mx-auto flex w-full max-w-[1000px] flex-col gap-7 px-6 pt-6 pb-8">
      <UserMessage>agent-core 的插件加载在 Windows 上偶发失败，帮我查一下原因并修复。</UserMessage>

      <article className="space-y-3 text-body text-fg">
        <StepTimeline summary="已完成 4 步 · 3.2s · 1.4k tokens" steps={DONE_STEPS} />
        <h3 className="text-heading">原因</h3>
        <p>
          失败只出现在插件目录经过符号链接或网络映射的机器上。std::fs::canonicalize 在 Windows
          上返回带扩展长度前缀的路径，而 libloading 底层调用的 LoadLibraryExW
          对这种前缀的处理与普通路径不同，依赖解析会在部分系统版本上失败，所以表现为偶发而不是必现。
        </p>
        <ul className="list-disc space-y-1 pl-5">
          <li>只在 Windows 上复现，Linux 与 macOS 的 canonicalize 不加前缀；</li>
          <li>
            失败的测试是 <code className="rounded-xs bg-surface-subtle px-1 font-mono text-code">loads_from_unc_path</code>；
          </li>
          <li>修复方式是改用 dunce::canonicalize，它在安全时去掉前缀，其余情况原样返回。</li>
        </ul>
        <div className="relative">
          <pre className="overflow-x-auto rounded-md border border-hairline bg-surface-subtle p-4 font-mono text-code">
            <code>{CODE}</code>
          </pre>
          <div className="absolute top-2 right-2">
            <IconAction label="复制代码">
              <Copy size={14} strokeWidth={1.6} aria-hidden />
            </IconAction>
          </div>
        </div>
        <p>
          The failure only shows up when the plugin directory sits behind a symlink or a mapped network drive, because the
          canonicalized path carries an extended-length prefix that the loader resolves differently from a plain path.
        </p>
        <div className="-ml-1.5 flex gap-0.5">
          <IconAction label="复制回复">
            <Copy size={14} strokeWidth={1.6} aria-hidden />
          </IconAction>
          <IconAction label="重试">
            <RotateCcw size={14} strokeWidth={1.6} aria-hidden />
          </IconAction>
        </div>
        {/* 页面上还有一张更新的高危卡，默认焦点归它；本卡的焦点规则由 ApprovalCard.test.tsx 单独覆盖。 */}
        <ApprovalCard
          risk="normal"
          title="请求执行终端命令"
          detail="cargo test -p agent-core --test plugin_loading"
          autoFocus={false}
        />
      </article>

      <UserMessage>顺便把旧的缓存目录清掉。</UserMessage>

      <article className="text-body text-fg">
        <StepTimeline summary="正在读取 crates/agent-core/src/lib.rs" steps={RUNNING_STEPS} running />
        <ApprovalCard risk="high" title="请求删除工作区外的目录" detail="rm -r ../shared/agent-cache" />
      </article>
    </div>
  );
}
