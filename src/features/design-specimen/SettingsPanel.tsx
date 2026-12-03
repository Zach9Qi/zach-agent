import { useState } from "react";

import { Button } from "@/lib/ui/button";
import { Select, type SelectOption } from "@/lib/ui/select";
import { SettingsGroup, SettingsRow } from "@/lib/ui/settings-group";

const THEME_OPTIONS: readonly SelectOption[] = [
  { value: "system", label: "跟随系统" },
  { value: "light", label: "浅色" },
  { value: "dark", label: "深色" },
];

const LANG_OPTIONS: readonly SelectOption[] = [
  { value: "zh-CN", label: "简体中文" },
  { value: "en-US", label: "English" },
];

const RETENTION_OPTIONS: readonly SelectOption[] = [
  { value: "30d", label: "30 天" },
  { value: "90d", label: "90 天" },
  { value: "forever", label: "永久" },
];

// 设置面板演示区：两个分组覆盖自定义 Select 与按钮两类控件，有说明与无说明的行混排，亮/暗下核对分组容器。
export function SettingsPanel() {
  const [theme, setTheme] = useState("system");
  const [lang, setLang] = useState("zh-CN");
  const [retention, setRetention] = useState("30d");

  return (
    <section aria-label="设置面板" className="mx-auto max-w-[640px] space-y-6 px-6 py-8">
      <SettingsGroup title="通用">
        <SettingsRow
          label="外观"
          description="跟随系统时随 macOS 外观自动切换"
          control={(ids) => (
            <Select
              {...ids}
              size="sm"
              value={theme}
              options={THEME_OPTIONS}
              onValueChange={setTheme}
            />
          )}
        />
        <SettingsRow
          label="界面语言"
          control={(ids) => (
            <Select
              {...ids}
              size="sm"
              value={lang}
              options={LANG_OPTIONS}
              onValueChange={setLang}
            />
          )}
        />
      </SettingsGroup>
      <SettingsGroup title="数据与隐私">
        <SettingsRow
          label="审计日志保留"
          description="超过期限的工具调用记录会被删除"
          control={(ids) => (
            <Select
              {...ids}
              size="sm"
              value={retention}
              options={RETENTION_OPTIONS}
              onValueChange={setRetention}
            />
          )}
        />
        <SettingsRow
          kind="action"
          label="本地知识库索引"
          description="删除后下次检索时重建，约需数分钟"
          control={(ids) => (
            <Button variant="outline" className="h-7 px-3" {...ids}>
              清除索引
            </Button>
          )}
        />
      </SettingsGroup>
    </section>
  );
}
