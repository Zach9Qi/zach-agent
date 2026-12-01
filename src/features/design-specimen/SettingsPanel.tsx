import type { ComponentProps } from "react";

import { Button } from "@/lib/ui/button";
import { SettingsGroup, SettingsRow } from "@/lib/ui/settings-group";

// 原生 select 只为演示行内控件对齐；独立 Select 原语不在 T-007 范围内。
function NativeSelect({ options, ...props }: ComponentProps<"select"> & { options: string[] }) {
  return (
    <select
      className="h-7 rounded-sm border border-border-strong bg-transparent px-2 text-ui text-fg focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
      {...props}
    >
      {options.map((option) => (
        <option key={option}>{option}</option>
      ))}
    </select>
  );
}

// 设置面板演示区：两个分组覆盖 select 与按钮两类控件，有说明与无说明的行混排，亮/暗下核对分组容器。
export function SettingsPanel() {
  return (
    <section aria-label="设置面板" className="mx-auto max-w-[640px] space-y-6 px-6 py-8">
      <SettingsGroup title="通用">
        <SettingsRow
          label="外观"
          description="跟随系统时随 macOS 外观自动切换"
          control={(ids) => <NativeSelect {...ids} options={["跟随系统", "浅色", "深色"]} />}
        />
        <SettingsRow label="界面语言" control={(ids) => <NativeSelect {...ids} options={["简体中文", "English"]} />} />
      </SettingsGroup>
      <SettingsGroup title="数据与隐私">
        <SettingsRow
          label="审计日志保留"
          description="超过期限的工具调用记录会被删除"
          control={(ids) => <NativeSelect {...ids} options={["30 天", "90 天", "永久"]} />}
        />
        <SettingsRow
          label="本地知识库索引"
          description="删除后下次检索时重建，约需数分钟"
          control={(ids) => (
            <Button variant="outline" className="h-7 px-3" aria-describedby={ids["aria-describedby"]}>
              清除索引
            </Button>
          )}
        />
      </SettingsGroup>
    </section>
  );
}
