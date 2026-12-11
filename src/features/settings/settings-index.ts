import { matchesQuery, tokenizeQuery } from "@/lib/search-query";
import type { SecurityPolicyDto } from "@/types/ipc-policy";
import type { ProviderProfileDto } from "@/types/ipc-provider";
import type { SettingsTabId } from "@/types/ui-navigation";

export type { SettingsTabId };

export interface SettingsTabMeta {
  id: SettingsTabId;
  label: string;
}

export const SETTINGS_TABS: readonly SettingsTabMeta[] = [
  { id: "general", label: "通用" },
  { id: "providers", label: "模型广场" },
  { id: "security", label: "安全与权限" },
  { id: "about", label: "关于" },
];

// 空搜索态提示词单一真相源：UI 提示文案与结构测试共同引用，防止示例词搜不到自身。
export const SEARCH_EXAMPLE_KEYWORDS = [
  "外观",
  "步数",
  "模型",
  "密钥",
  "终端",
  "禁用路径",
  "版本",
] as const;

export const GENERAL_APPEARANCE_KEYWORDS = [
  "通用",
  "外观主题与基础偏好",
  "外观",
  "主题外观",
  "主题",
  "深色",
  "浅色",
  "暗色",
  "亮色",
  "跟随系统",
  "自动匹配操作系统深浅模式",
  "配色",
  "general",
  "appearance",
  "theme",
  "dark",
  "light",
  "system",
].join(" ");

export const GENERAL_EXECUTION_KEYWORDS = [
  "通用",
  "执行",
  "单轮步数上限",
  "单轮最大步数",
  "最大步数",
  "执行步数",
  "步数",
  "步数上限",
  "不限",
  "不设上限",
  "工具循环",
  "general",
  "execution",
  "steps",
  "maxsteps",
  "max_steps",
  "unlimited",
].join(" ");

export const GENERAL_COMPACTION_KEYWORDS = [
  "通用",
  "上下文压缩",
  "自动压缩上下文",
  "自动压缩触发阈值",
  "自动压缩",
  "触发阈值",
  "上下文",
  "压缩",
  "阈值",
  "compact",
  "compaction",
  "auto compact",
  "autocompact",
  "threshold",
  "context",
  "general",
].join(" ");

export const GENERAL_TERMINAL_KEYWORDS = [
  "通用",
  "终端",
  "受控终端",
  "终端 shell",
  "默认 shell",
  "shell",
  "powershell",
  "windows powershell",
  "pwsh",
  "git bash",
  "bash",
  "zsh",
  "terminal",
  "general",
].join(" ");

// 静态界面控件与标签关键词：每项由 settings-index.test.ts 守卫核对真实存在于设置域非测试源码中。
export const PROVIDERS_UI_KEYWORDS = [
  "模型广场",
  "已添加服务商",
  "添加服务商",
  "快速添加",
  "服务商",
  "配置名称",
  "接口类型",
  "Base URL",
  "高级",
  "认证模式",
  "最大输出 Token",
  "流式用量统计",
  "API 密钥",
  "可用模型",
  "展示名称",
  "上下文窗口",
  "输出 Token 上限",
  "输入单价",
  "输出单价",
  "同步模型",
  "手动添加模型",
  "搜索模型",
  "模型测试",
  "批量测试",
  "连通性",
] as const;

const PROVIDERS_SYNONYM_KEYWORDS = [
  "模型与连接",
  "模型与连接配置",
  "新增连接配置",
  "新增配置",
  "系统钥匙串",
  "同步可用模型",
  "自定义模型",
  "可用模型列表",
  "网关",
  "连通测试",
  "测试连接",
  "maxOutputTokens",
  "上下文窗口覆写",
  "模型上下文窗口",
  "窗口覆写",
  "窗口上限",
  "单模型覆写",
  "模型单价",
  "定价",
  "modelOverrides",
  "context window",
  "contextWindow",
  "window",
  "model",
  "provider",
  "preset",
  "profile",
  "api",
  "key",
  "keychain",
  "base url",
  "sync",
  "custom",
  "advanced",
  "anthropic",
  "openai",
  "deepseek",
  "openrouter",
  "moonshot",
  "kimi",
  "zhipu",
  "dashscope",
  "qwen",
  "chat",
  "completions",
  "responses",
] as const;

export const PROVIDERS_SECTION_KEYWORDS = [
  ...PROVIDERS_UI_KEYWORDS,
  ...PROVIDERS_SYNONYM_KEYWORDS,
].join(" ");

export const SECURITY_BASELINE_KEYWORDS = [
  "高危终端命令拦截",
  "高危命令拒绝基线",
  "始终开启",
  "强制开启",
  "根目录递归删除",
  "磁盘格式化",
  "远程脚本管道执行",
  "提权",
  "编码混淆命令",
  "终端",
  "exec",
].join(" ");

export const SECURITY_BUILTIN_KEYWORDS = [
  "安全与权限",
  "工具权限",
  "默认工具权限",
  "读取文件",
  "写入文件",
  "编辑文件",
  "搜索内容",
  "查找文件",
  "终端命令",
  "终端管理",
  "受控终端",
  "允许",
  "询问",
  "每次询问",
  "拒绝",
  "一律拒绝",
  SECURITY_BASELINE_KEYWORDS,
  "security",
  "policy",
  "builtin",
  "tool",
  "read",
  "write",
  "edit",
  "grep",
  "find",
  "exec",
  "terminals",
  "allow",
  "ask",
  "deny",
].join(" ");

export const SECURITY_CUSTOM_RULES_KEYWORDS = [
  "安全与权限",
  "自定义规则",
  "自定义审批规则",
  "添加规则",
  "新增自定义规则",
  "新增规则",
  "规则名称",
  "规则 ID",
  "策略动作",
  "风险级别",
  "目标工具",
  "作用范围",
  "工作区边界",
  "路径模式",
  "命令模式",
  "原因说明",
  "规则说明",
  "工作区内",
  "工作区外",
  "任意位置",
  "允许",
  "询问",
  "拒绝",
  "security",
  "policy",
  "custom",
  "rule",
  "approval",
  "allow",
  "ask",
  "deny",
  "risk",
  "boundary",
].join(" ");

export const SECURITY_DENIED_PATHS_KEYWORDS = [
  "安全与权限",
  "禁止访问的路径",
  "敏感路径禁用模式",
  "新增禁止访问路径",
  "新增禁用路径",
  "禁用路径",
  "敏感路径",
  "禁用模式",
  "黑名单",
  "恢复默认",
  "security",
  "policy",
  "denied",
  "path",
  "pattern",
  ".env",
  "secrets",
  "pem",
  "key",
].join(" ");

export const ABOUT_SECTION_KEYWORDS = [
  "关于",
  "运行环境",
  "版本信息",
  "桌面壳",
  "内核",
  "运行平台",
  "平台",
  "复制信息",
  "about",
  "version",
  "platform",
  "runtime",
  "zach-agent",
  "agent-core",
].join(" ");

export function profileMatchesQuery(profile: ProviderProfileDto, query: string): boolean {
  return matchesQuery(
    query,
    profile.name,
    profile.id,
    profile.preset,
    profile.protocol,
    profile.baseUrl,
    ...profile.syncedModels,
    ...profile.customModels,
    ...Object.values(profile.resolvedModels).map((meta) => meta.displayName),
  );
}

export interface SettingsSearchMatch {
  general: boolean;
  generalAppearance: boolean;
  generalExecution: boolean;
  generalCompaction: boolean;
  generalTerminal: boolean;
  providers: boolean;
  securityBuiltin: boolean;
  securityCustomRules: boolean;
  securityDeniedPaths: boolean;
  about: boolean;
}

export function evaluateSettingsSearch(
  query: string,
  profiles: readonly ProviderProfileDto[],
  policy: SecurityPolicyDto | null,
): SettingsSearchMatch {
  if (tokenizeQuery(query).length === 0) {
    return {
      general: true,
      generalAppearance: true,
      generalExecution: true,
      generalCompaction: true,
      generalTerminal: true,
      providers: true,
      securityBuiltin: true,
      securityCustomRules: true,
      securityDeniedPaths: true,
      about: true,
    };
  }

  const generalAppearance = matchesQuery(query, GENERAL_APPEARANCE_KEYWORDS);
  const generalExecution = matchesQuery(query, GENERAL_EXECUTION_KEYWORDS);
  const generalCompaction = matchesQuery(query, GENERAL_COMPACTION_KEYWORDS);
  const generalTerminal = matchesQuery(query, GENERAL_TERMINAL_KEYWORDS);
  const general = generalAppearance || generalExecution || generalCompaction || generalTerminal;
  const providers =
    matchesQuery(query, PROVIDERS_SECTION_KEYWORDS) ||
    profiles.some((profile) => profileMatchesQuery(profile, query));

  const securityBuiltin = matchesQuery(query, SECURITY_BUILTIN_KEYWORDS);
  const customRules = policy?.customRules ?? [];
  const securityCustomRules =
    matchesQuery(query, SECURITY_CUSTOM_RULES_KEYWORDS) ||
    customRules.some((rule) =>
      matchesQuery(
        query,
        rule.id,
        rule.effect,
        rule.toolName,
        rule.pathPattern,
        rule.commandPattern,
        rule.reason,
      ),
    );
  const deniedPatterns = policy?.deniedPathPatterns ?? [];
  const securityDeniedPaths =
    matchesQuery(query, SECURITY_DENIED_PATHS_KEYWORDS) ||
    deniedPatterns.some((pattern) => matchesQuery(query, pattern));
  const about = matchesQuery(query, ABOUT_SECTION_KEYWORDS);

  return {
    general,
    generalAppearance,
    generalExecution,
    generalCompaction,
    generalTerminal,
    providers,
    securityBuiltin,
    securityCustomRules,
    securityDeniedPaths,
    about,
  };
}
