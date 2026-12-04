# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## 项目状态

已实现 Alt+Space 应用启动器 v1,可作为常驻后台进程运行。全局热键通过 `RegisterHotKey` 注册(线程级、`MOD_NOREPEAT`),由系统识别后投递 `WM_HOTKEY`,命名互斥量保证单实例。固定热键为 `Alt+Space`(启动器)与 `Alt+K`(速查面板);用户可在 `config.json` 中声明 `run` / `run-toggle` 自定义动作,按分组展示在速查面板,并在运行期间热加载。启动器窗口无边框、置顶、居中,每次唤起重建;应用索引合并开始菜单快捷方式与 UWP 应用,去重后按区域感知排序,支持浏览、模糊搜索和启动。应用索引由开始菜单 `.lnk`、`shell:AppsFolder` 与注册表 App Paths 组装。日志写入 `%LOCALAPPDATA%\kalpa-quick-menu\app.log`。当前测试全部通过,`cargo check` 无 warning。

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
- 目标平台是 Windows;依赖 `gpui-kit 0.12`(启用 `gpui-fast` feature)与 `windows 0.62`。
- 不要改回 `WH_KEYBOARD_LL` 低级键盘钩子。旧实现为强占系统默认的 `Win+Space`(输入法切换)而吞掉了和弦的 Win/Space 抬起事件,导致这两个键在系统层面一直处于按下状态,所有依赖它们的快捷键全局失效。`Alt+Space` 不冲突,`RegisterHotKey` 只吞掉注册的组合,不影响其他输入。代价是系统窗口菜单的 `Alt+Space` 被占用,进程退出后恢复。
- 项目无托盘、无开机自启;运行中的进程只能通过终端中断或任务管理器退出。不要用 `cargo run` 做自动化验证,它会注册全局热键并打开窗口。
- 仓库提交 `Cargo.lock` 以保证构建可复现;`.gitignore` 只忽略 `/target`。

## 代码结构

分成四层:

- `core`:纯 Rust,无 gpui / Windows 依赖。包含交互状态机(`menu`)、应用索引的合并/去重/排序与维护类条目过滤(`app_index`)、模糊搜索(`search`)、可见性状态(`visibility`),以及自定义热键的配置解析、`run-toggle` 决策与速查面板模型(`shortcuts`)。测试集中在这些模块。
- `platform`:Windows 适配层。`apps` 负责开始菜单、AppsFolder 与 App Paths 的扫描和解析;`config` 负责配置文件路径、首次生成、mtime 防抖与运行时读取;`hotkey` 注册固定热键与自定义热键、运行消息循环,并在同一线程上用 `WM_TIMER` 轮询配置文件;`launch` 调用 ShellExecute 或直接创建进程;`toggle` 执行 `run-toggle` 的窗口切换。另有 `logging`、`single_instance`、`display`、`sort`。
- `ui`:gpui 窗口、搜索框、列表渲染和事件翻译;把键盘/鼠标事件交给 `core` 的状态机,并执行其返回的效果。速查面板是独立窗口,`HotkeyMessage::Reloaded` 到达时同步更新其分组内容。
- `main`:装配顺序为日志初始化 → 单实例检查 → 应用索引扫描 → 加载配置 → 热键线程 → gpui 事件循环。单实例检查必须早于索引扫描。

应用条目从开始菜单快捷方式启动时直接打开 `.lnk`,以保留参数与工作目录;UWP 条目通过 `shell:AppsFolder\<AppID>` 启动。

## 配置与热加载

配置文件固定在 `%LOCALAPPDATA%\kalpa-quick-menu\config.json`,schema 与热键语法见 README。实现上的关键约定:

- 首次启动且文件不存在时生成带 `_readme` 的空 `groups` 示例;运行期间删除文件视为“没有自定义热键”,**不要**在热加载路径中重新生成。
- 解析分两层:文档级错误(JSON 非法、缺少 `groups`)时 `ParsedShortcuts::can_replace()` 为 false,保留上一份配置;单条动作错误只跳过该条。
- mtime 轮询与防抖在 `platform::config::MtimeDebounce`,热键线程用 `WM_TIMER` 驱动,不额外开线程。防抖与文件生命周期测试使用注入的时间与临时目录,不依赖真实 `%LOCALAPPDATA%`。
- 重载时先注销全部旧的自定义 id,再按新配置从 `CUSTOM_HOTKEY_ID_BASE` 重新分配;`Alt+Space` 与 `Alt+K` 只注册一次,不受热加载影响。
- 速查面板只显示实际注册成功的动作;`Alt+K` 面板内容通过 `HotkeyMessage::Reloaded` 同步。

## Agent skills

### Issue tracker

GitHub Issues via the `gh` CLI. See `docs/agents/issue-tracker.md`.

### Triage labels

Five canonical roles with default names. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context layout: root `GLOSSARY.md` plus `docs/adr/`. See `docs/agents/domain.md`.
