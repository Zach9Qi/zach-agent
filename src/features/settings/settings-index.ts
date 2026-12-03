import type { ProviderProfileDto, SecurityPolicyDto, SettingsTabId } from "@/types/chat";

export type { SettingsTabId };

export interface SettingsTabMeta {
  id: SettingsTabId;
  label: string;
  description: string;
}

export const SETTINGS_TABS: readonly SettingsTabMeta[] = [
  { id: "general", label: "通用", description: "外观主题与基础偏好" },
  { id: "providers", label: "模型与连接", description: "多协议连接配置、密钥与可用模型" },
  { id: "security", label: "安全与权限", description: "默认工具权限、自定义审批规则与禁用路径" },
  { id: "about", label: "关于", description: "应用版本与桌面运行环境" },
];

export const GENERAL_APPEARANCE_KEYWORDS =
  "通用 外观 主题 深色 浅色 暗色 亮色 跟随系统 配色 general appearance theme dark light system";

export const PROVIDERS_SECTION_KEYWORDS =
  "模型 连接 配置 协议 密钥 钥匙串 地址 同步 自定义 网关 model provider profile api key keychain base url sync custom anthropic openai chat completions responses";

export const SECURITY_BUILTIN_KEYWORDS =
  "安全 权限 默认 工具 高危 命令 基线 文件 读取 列举 目录 写入 编辑 终端 允许 询问 拒绝 security policy builtin tool file_read file_list file_write file_edit terminal_exec allow ask deny";

export const SECURITY_CUSTOM_RULES_KEYWORDS =
  "安全 权限 自定义 审批 规则 允许 询问 拒绝 风险 工作区 边界 路径 命令 security policy custom rule approval allow ask deny risk boundary";

export const SECURITY_DENIED_PATHS_KEYWORDS =
  "安全 权限 敏感 路径 禁用 黑名单 模式 密钥 恢复默认 security policy denied path pattern .env secrets pem key";

export const ABOUT_SECTION_KEYWORDS =
  "关于 版本 平台 诊断 运行时 架构 about version platform runtime zach-agent";

export function tokenizeQuery(query: string): string[] {
  return query
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .filter((token) => token.length > 0);
}

// 多词 AND 匹配：所有搜索词均须在拼接文本中出现（大小写不敏感）。
export function matchSettingsQuery(
  query: string,
  ...haystacks: ReadonlyArray<string | null | undefined>
): boolean {
  const tokens = tokenizeQuery(query);
  if (tokens.length === 0) return true;
  const corpus = haystacks.filter((item): item is string => Boolean(item)).join(" ").toLowerCase();
  return tokens.every((token) => corpus.includes(token));
}

export function profileMatchesQuery(profile: ProviderProfileDto, query: string): boolean {
  return matchSettingsQuery(
    query,
    profile.name,
    profile.id,
    profile.protocol,
    profile.baseUrl,
    ...profile.syncedModels,
    ...profile.customModels,
  );
}

export interface SettingsSearchMatch {
  general: boolean;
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
      providers: true,
      securityBuiltin: true,
      securityCustomRules: true,
      securityDeniedPaths: true,
      about: true,
    };
  }

  const general = matchSettingsQuery(query, GENERAL_APPEARANCE_KEYWORDS);
  const providers =
    matchSettingsQuery(query, PROVIDERS_SECTION_KEYWORDS) ||
    profiles.some((profile) => profileMatchesQuery(profile, query));

  const securityBuiltin = matchSettingsQuery(query, SECURITY_BUILTIN_KEYWORDS);
  const customRules = policy?.customRules ?? [];
  const securityCustomRules =
    matchSettingsQuery(query, SECURITY_CUSTOM_RULES_KEYWORDS) ||
    customRules.some((rule) =>
      matchSettingsQuery(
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
    matchSettingsQuery(query, SECURITY_DENIED_PATHS_KEYWORDS) ||
    deniedPatterns.some((pattern) => matchSettingsQuery(query, pattern));
  const about = matchSettingsQuery(query, ABOUT_SECTION_KEYWORDS);

  return {
    general,
    providers,
    securityBuiltin,
    securityCustomRules,
    securityDeniedPaths,
    about,
  };
}
