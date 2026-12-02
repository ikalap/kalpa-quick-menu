# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## 项目状态

这是一个刚初始化的脚手架仓库:单二进制 crate,`src/main.rs` 目前只有 `Hello, world!`。依赖只有 `gpui-kit 0.12`(启用 `gpui-fast` feature,即 longbridge 的 gpui 分支),`cargo check` 已通过,但尚未写入任何使用 `gpui-kit` 的代码。README 描述的目标是**用 Win+Space 唤出的快速启动菜单**。在实现之前,不要假定已有 UI 代码或热键逻辑存在。

## 常用命令

```bash
cargo build              # 构建
cargo run                # 运行
cargo test               # 运行全部测试
cargo test <test_name>   # 运行单个测试(子串匹配)
cargo check              # 快速类型检查,比 build 快
cargo fmt                # 格式化
cargo clippy             # lint
```

## 环境约束

- **工具链必须 ≥ 1.100**:`gpui-fast-macros 0.1.20` 和 `gpui-pre-macros 0.3.15` 使用了 `str::trim_prefix`(feature `trim_prefix_suffix`),该 API 在 1.100 才稳定。低于 1.100 会报 E0658,且无法用 stable 上的 workaround 绕过(gpui 上游未加 `#![feature]`)。本项目已验证在 rustc 1.100.1 上可编译。
- 目标平台是 Windows。`Win+Space` 是 Windows 系统默认的输入法切换快捷键,实现全局热键前需要考虑冲突(例如改用 `RegisterHotKey` 注册后与输入法的交互,或选择其他组合键)。
- 二进制 crate 应提交 `Cargo.lock` 以保证构建可复现;当前 `.gitignore` 只忽略 `/target`,但 lockfile 尚未生成/提交。

## 代码结构

目前只有单文件入口 `src/main.rs`。引入 gpui/gpui-kit 后,预期会把入口拆分为:应用/窗口初始化、菜单视图组件、全局热键注册、启动项数据源。真正做到这一步时再据此更新本文件。

## Agent skills

### Issue tracker

GitHub Issues via the `gh` CLI. See `docs/agents/issue-tracker.md`.

### Triage labels

Five canonical roles with default names. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context layout: root `GLOSSARY.md` plus `docs/adr/`. See `docs/agents/domain.md`.
