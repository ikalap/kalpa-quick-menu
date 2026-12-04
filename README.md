# kalpa-quick-menu

一个常驻后台的 Windows 快速启动菜单。

## 功能

- `Alt+Space` 打开或关闭启动器：浏览、模糊搜索开始菜单应用与 UWP 应用并启动。
- 在 `config.json` 中声明自定义全局热键，用 `run` 或 `run-toggle` 直接启动常用程序。
- `Alt+K` 打开只读的速查面板，按分组列出所有生效的热键。
- 修改配置后无需重启，约 1 秒内自动生效。
- 单实例运行；日志写入 `%LOCALAPPDATA%\kalpa-quick-menu\app.log`。

## 构建与运行

需要 Windows 与 Rust 1.100 及以上（`gpui-fast-macros` 依赖 1.100 稳定的 `str::trim_prefix`）。

```bash
cargo build
cargo run
cargo test
```

启动器运行期间会占用 `Alt+Space` 与 `Alt+K`，退出后恢复。自定义热键被其他软件占用时只跳过该条并记录日志。

## 配置文件

配置固定在 `%LOCALAPPDATA%\kalpa-quick-menu\config.json`。首次启动时自动生成一份带 `_readme` 说明、`groups` 为空的示例配置，不会凭空占用任何热键。

- 启动日志会打印配置文件的路径。
- 运行期间删除配置文件视为“没有自定义热键”，不会重新生成；下次启动才会补生成示例。
- `groups` 的数组顺序就是速查面板的展示顺序；未知字段（例如 `_readme`）一律忽略，保证旧版本配置在新版本中仍可使用。

### Schema

```json
{
  "groups": [
    {
      "name": "编辑器",
      "actions": [
        {
          "hotkey": "ctrl+alt+n",
          "type": "run",
          "path": "%LOCALAPPDATA%\\Programs\\editor\\editor.exe",
          "args": ["--new-window", "D:\\code"],
          "cwd": "D:\\code",
          "description": "打开编辑器"
        },
        {
          "hotkey": "ctrl+alt+t",
          "type": "run-toggle",
          "path": "C:\\Windows\\System32\\notepad.exe",
          "description": "记事本"
        }
      ]
    }
  ]
}
```

| 字段 | 必填 | 说明 |
| --- | --- | --- |
| `groups` | 是 | 顶层数组，顺序即展示顺序 |
| `group.name` | 否 | 分组标题；省略或为空时面板不显示标题 |
| `group.actions` | 是 | 动作数组；空组在面板中隐藏 |
| `action.hotkey` | 是 | 全局热键，见下方语法 |
| `action.type` | 是 | `run` 或 `run-toggle` |
| `action.path` | 是 | exe 的绝对路径，支持 `%VAR%` 环境变量 |
| `action.args` | 否 | 字符串数组，默认空；逐项传递，不经过 shell |
| `action.cwd` | 否 | 工作目录的绝对路径，支持 `%VAR%`；默认 exe 所在目录 |
| `action.description` | 否 | 速查面板中的描述；省略时显示 exe 文件名 |

`path` 与 `cwd` 展开环境变量后必须是绝对路径，否则只跳过该条并记录日志。`Alt+Space` 与 `Alt+K` 是系统保留热键，不能配置；配置内重复的热键只有第一条生效。所有错误都只影响对应条目，其余热键和启动器本身照常工作。

### 热键语法

用 `+` 连接，大小写不敏感，修饰键顺序任意：

- 修饰键：`ctrl`（或 `control`）、`alt`、`shift`、`win`（或 `windows` / `super` / `meta`）
- 主键：`a`–`z`、`0`–`9`、`f1`–`f24`、`space`、`tab`、`enter`、`escape`、`backspace`、`delete`、`insert`、`home`、`end`、`pageup`、`pagedown`、`left`、`right`、`up`、`down`

示例：`alt+k`、`ctrl+shift+f5`、`win+space`、`f9`。

### run 与 run-toggle

- `run`：每次触发都启动一个新进程，适合需要多开或只启动一次的程序。
- `run-toggle`：按可执行文件路径（大小写不敏感，`/` 与 `\` 等价）识别已在运行的程序：
  - 程序未运行：像 `run` 一样启动它。
  - 程序在前台：最小化它的所有可见顶层窗口。
  - 程序在后台或已最小化：恢复并切换到前台；`SetForegroundWindow` 被拒绝时用 `AttachThreadInput` 兜底。
  - 进程存在但没有可见窗口（托盘程序）：不做任何操作。
  - 同一 exe 有多个实例时，切换到 Z 序最靠前的可见窗口。

动作参数逐项传给进程，不经过 shell，因此带空格的参数保持完整，也没有注入风险。

## 速查面板

`Alt+K` 打开独立的只读速查面板，再按一次 `Alt+K`、按 `Esc` 或让窗口失焦都会关闭。面板按配置顺序展示：

1. 系统热键分组：`Alt+Space`（启动器）与 `Alt+K`（速查面板）。
2. 配置中的分组与动作，只列出实际注册成功的条目。

打开速查面板不会影响 `Alt+Space` 启动器，两个窗口互相独立。

## 热加载

运行期间轮询 `config.json` 的修改时间（约 1 秒防抖），检测到稳定变化后自动重载：

- 解析成功：注销旧的自定义热键，按新配置重新注册，并同步更新 `Alt+K` 面板。
- 单条配置有错：跳过该条，其余有效条目照常生效。
- 整个文档无法解析（JSON 写坏、缺少 `groups`）：保留上一份可用配置与现有热键，只记录错误日志。
- 文件被删除：注销全部自定义热键，视为“没有自定义热键”，不会重新生成。

热加载只影响自定义热键；`Alt+Space` 与 `Alt+K` 始终可用。注销与重注册使用热键线程上的固定 id 分配，旧 id 会先全部注销，不会泄漏或重复。

## 已知限制

- 运行期间启动器占用 `Alt+Space`，系统的窗口菜单快捷键暂时不可用，退出后恢复。
- 没有托盘图标与开机自启，只能通过终端或任务管理器退出进程。
- 自定义动作不进入 `Alt+Space` 的应用搜索，与应用索引保持两套入口。
- 不执行 shell 命令、URL、文档或 `shell:` 目标，只运行 exe。

## 技术栈

- gpui-kit —— gpui 框架的组件包装 https://github.com/longbridge/gpui-kit
- windows-rs —— Win32 API 绑定
