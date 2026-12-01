// 样板页的静态演示数据：不接 IPC、模型或存储（T-006 范围），内容选得接近 M1 的真实形态，
// 方便同时校准长标题截断、中英文行长与路径类等宽文本。

export interface DemoSession {
  id: string;
  title: string;
}

export interface DemoSessionGroup {
  label: string;
  sessions: DemoSession[];
}

export const SESSION_GROUPS: DemoSessionGroup[] = [
  {
    label: "今天",
    sessions: [
      { id: "s1", title: "排查插件加载在 Windows 上偶发失败" },
      { id: "s2", title: "给 agent-core 的 Trait SPI 补文档注释" },
    ],
  },
  {
    label: "昨天",
    sessions: [
      { id: "s3", title: "对比 SQLite 与 sled 作为会话存储的取舍" },
      { id: "s4", title: "整理 Tauri 2 窗口权限配置" },
    ],
  },
  {
    label: "更早",
    sessions: [
      { id: "s5", title: "设计审批卡的三段按钮与默认焦点" },
      { id: "s6", title: "把 e2e 冒烟测试迁到独立端口避免与 tauri dev 冲突" },
    ],
  },
];

export type StepKind = "think" | "read" | "command" | "search";

export interface DemoStep {
  id: string;
  kind: StepKind;
  action: string;
  target: string;
  duration?: string;
  input: string;
  output: string;
  error?: string;
  running?: boolean;
}

export const DONE_STEPS: DemoStep[] = [
  {
    id: "d1",
    kind: "search",
    action: "搜索",
    target: "load_plugin",
    duration: "0.3s",
    input: '{ "pattern": "load_plugin", "path": "crates/" }',
    output: "crates/agent-core/src/plugin.rs:42\ncrates/agent-core/src/plugin.rs:88",
  },
  {
    id: "d2",
    kind: "read",
    action: "读取",
    target: "crates/agent-core/src/plugin.rs",
    duration: "0.4s",
    input: '{ "path": "crates/agent-core/src/plugin.rs", "lines": "30-110" }',
    output: "fn load_plugin(path: &Path) -> Result<Plugin> {\n    let lib = unsafe { Library::new(path)? };\n    ...",
  },
  {
    id: "d3",
    kind: "command",
    action: "执行",
    target: "cargo test -p agent-core plugin",
    duration: "1.9s",
    input: '{ "cmd": "cargo test -p agent-core plugin" }',
    output: "test plugin::loads_from_unc_path ... FAILED",
    error: "退出码 101：loads_from_unc_path 失败，canonicalize 返回的 UNC 前缀未被剥离",
  },
  {
    id: "d4",
    kind: "think",
    action: "分析",
    target: "UNC 路径前缀与 dunce::canonicalize 的差异",
    duration: "0.6s",
    input: "（推理过程，无工具入参）",
    output: "std::fs::canonicalize 在 Windows 上返回带 UNC 前缀的路径，libloading 拒绝加载。",
  },
];

export const RUNNING_STEPS: DemoStep[] = [
  {
    id: "r1",
    kind: "search",
    action: "搜索",
    target: "agent-cache",
    duration: "0.2s",
    input: '{ "pattern": "agent-cache" }',
    output: "crates/agent-core/src/lib.rs:17",
  },
  {
    id: "r2",
    kind: "read",
    action: "读取",
    target: "crates/agent-core/src/lib.rs",
    running: true,
    input: '{ "path": "crates/agent-core/src/lib.rs" }',
    output: "（读取中）",
  },
];
