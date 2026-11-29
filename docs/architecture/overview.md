---
status: active
updated: 2026-11-29
---

# 架构总览

> 工程骨架由 T-001 搭建，技术栈的最终决定写进 ADR-0002。T-001、T-002 完成后由实现者更新本文件。

## 默认技术栈
- 桌面壳：Tauri 2（Rust）
- 前端：React + TypeScript + Vite，包管理 pnpm
- 测试：前端 Vitest，Rust 用 cargo test，端到端用 Playwright（T-003）

## 目录约定
| 路径 | 内容 |
|---|---|
| src/ | 前端 |
| src-tauri/ | Rust 后端、Tauri 配置、capabilities |
| e2e/ | 端到端测试 |
| harness/ | AI 工作流的规则与状态（受保护） |
| docs/ | 系统记录 |

## 分层规则（T-002 负责机械化）
前端依赖只能单向：`types → lib → services → features → app`。services 是唯一调用 Tauri `invoke` 的层；features 之间不互相 import。

Rust 侧：`commands`（IPC 入口，只做参数校验与转换）→ `domain`（纯逻辑，不依赖 tauri）→ `infra`（文件、网络、模型调用）。

## 安全基线
- 每个 Tauri command 都在 capability 中显式授权，默认拒绝。
- 前端传入的路径、URL、命令参数在 Rust 侧校验。
- API 密钥只放在 Rust 侧的系统钥匙串里，不进前端、不进日志。

## 决策记录
见 [ADR 索引](adr/README.md)。
