# Orion Code

基于 **Rust + Tauri 2 + React** 的本地工作区管理与 AI Agent 开发桌面应用。

## 功能

| 模块 | 说明 |
|---|---|
| 仓库导入 | 选择本地目录（非 Git 目录可一键 `git init`），或通过 Git 链接克隆（实时显示进度） |
| 工作区 | 把任意仓库与工作树组合成工作区，**原地引用，不移动任何目录**：成员可以是仓库目录本身、仓库已有的任意工作树，或为工作区新建的工作树（新建时可「新建分支（基于任意分支）」或「检出已有/远程分支」，目录默认为仓库旁的 `<仓库名>.worktrees/<分支>`，可改为任意位置）。同一工作树可同时属于多个工作区，也可以在一个工作区里放同一仓库的多个工作树。工作区自己的目录由应用自动管理（应用数据目录下的 `workspaces/<id>/`，Windows 为 `%APPDATA%\dev.orion.code\workspaces\<id>\`，删除工作区时一并删除），只存放自动生成的 `AGENTS.md`/`CLAUDE.md`（列出各成员的绝对路径与分支，并提示 Agent 按路径分别搜索）和 `.code-workspace`（VS Code 多根工作区，绝对路径），也是工作区 AI 会话与默认终端的工作目录；每轮对话把所有成员目录交给 Agent：Claude Code 以 `--add-dir` 传入（并设置 `CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD=1`，各成员自己的 CLAUDE.md 同样生效），Codex 在可编辑模式下把它们设为沙箱的可写目录（`writableRoots`），Antigravity 以 `--add-dir` 及 ACP `additionalDirectories` 传入（自动读取 `AGENTS.md`），因此 Agent 能横跨这些目录读写。「文件」标签把每个成员显示为一个顶层文件夹（名称即成员名），文件操作直接作用于成员的真实位置。从工作区移除成员只是解除引用；为工作区新建的工作树可选择同时删除（及其分支）。删除工作区不会动任何成员，可选同时删除为它新建的工作树 |
| 工作树管理 | 集成在「分支与历史」侧栏的「工作树」分组：列出仓库全部 `git worktree`（包括在应用外创建的），显示分支、锁定/失效状态与所属工作区；单击切换查看该工作树的分支与历史。右键可打开、锁定/解锁、移动、加入工作区、删除（可强制、可同时删分支）；分组标题可新建工作树、`prune` 清理失效记录、`repair` 修复链接。分支/标签/提交的右键菜单支持「在新工作树中检出」「基于此新建工作树」，已被其他工作树检出的分支（WT）可双击切换过去。仓库页与工作区页一致：工作区的「分支与历史」顶部为仓库切换栏（显示分支、改动数、ahead/behind，右键可打开、打开源仓库、复制路径、从工作区移除），下方是同一套分支/历史/工作树视图 |
| 工作树分栏 | 侧栏在「工作区」与「仓库」之间新增「工作树」分栏，三者并存：平铺列出所有已导入仓库的 `git worktree`（不含仓库目录本身），分栏标题处的仓库筛选器可只看某个仓库的工作树（选择会记住），搜索框可匹配分支名、目录名和仓库名，窗口重新获得焦点时自动刷新。每个工作树都是独立的工作单元：有自己的 AI 会话、文件、终端、分支与历史、改动视图，会话以工作树目录为工作目录。分栏标题的「+」（已筛选仓库时直接在该仓库中新建）、仓库行悬停的「+」或右键菜单可新建工作树并直接打开；工作树页右上角菜单可锁定/解锁、移动、加入工作区、删除。工作区中的工作树同样列出（带 WS 标记），但从这里打开的会话与工作区自身的会话相互独立。新建/向工作区添加成员时，可为仓库选择「使用已有」，原地引用仓库目录或它的任一工作树；工作树栏右键菜单也可「加入工作区…」。移动工作树时其会话随之迁移，引用它的工作区也随之更新；Claude Code 按工作目录存放会话记录，因此续聊前会把记录复制到新目录对应的 `~/.claude/projects/` 子目录（遵循 `CLAUDE_CONFIG_DIR`），若哪里都找不到该记录则自动开启新的 Agent 会话并提示。删除工作树（或移除所属仓库/工作区）时一并删除其会话。「分支与历史」的工作树右键菜单、工作区仓库切换栏右键菜单均可「作为独立工作单元打开」 |
| 打开方式 | 仓库、工作区、单个工作树都可用 VS Code / 资源管理器打开；打开方式在「设置」中可自定义（程序 + 参数，`{path}` 占位） |
| 分支管理 | 本地/远程分支与标签列表、ahead/behind、检出、新建、重命名、删除、合并、变基、推送/强推、抓取、拉取、stash；合并、变基、cherry-pick、回滚出现冲突时，侧栏提示条显示进度（如变基 2/5）与冲突数，可直接继续、跳过或中止 |
| 提交历史 | Rust 端计算提交图谱车道布局，前端虚拟滚动渲染（可流畅浏览数万提交），支持全部分支/当前分支、提交信息搜索；提交详情含文件列表与差异；右键支持 cherry-pick、revert、reset、打标签、在此建分支 |
| AI 会话 | 在仓库或工作区下与本地 **Claude Code** / **Codex** / **Antigravity**（`agy`）CLI 会话：流式展示回复、工具调用（命令、编辑 diff、待办）、Token 与费用；会话可续聊（重启应用后依旧）、停止、重命名、删除；Agent 可在一轮中途提问（选项卡片，详见下文「Agent 中途提问」）；可设置权限等级、模型与思考强度（每个会话都明确传入思考强度：Claude Code `--effort`，Codex 为 `turn/start` 的 `effort`，Antigravity 为 ACP `thought_level`；可选等级取自 CLI 的官方模型信息——Claude Code 通过其 stream-json 协议的 `initialize` 返回各模型支持的等级，Codex 取其模型目录的 `supported_reasoning_levels`，Antigravity 取 `agy models` / ACP `configOptions`；新会话的默认模型与思考强度在「设置 → 新会话默认值」中按 Agent 设置）；输入栏的 ⏩ 按钮切换快速模式，每轮都明确传入（Claude Code 以 `--settings {"fastMode":true|false}` 传入，覆盖 settings.json 中的 `fastMode`，回传的 `fast_mode_state` 为冷却或未生效时按钮变淡并提示；Codex 开启时 `turn/start` 传 `serviceTier: "fast"`，关闭时仅当 `config.toml` 自己设置了 `service_tier` 才传 `"default"` 覆盖；Antigravity 当前无等价服务层级时自动隐藏），模型是否支持取自 Claude Code `initialize` 的 `supportsFastMode` 与 Codex 模型目录的 `service_tiers`，新会话是否默认开启同样在「新会话默认值」中设置；运行时有状态流光与完成摘要等动效，可在「设置 → 会话动效」中整体或逐项关闭 |
| 附件与图片 | 输入框可直接粘贴剪贴板中的图片（截图、浏览器复制的图片），也可点击 📎 选择多个文件或把文件拖入窗口；发送前显示缩略图，可逐个移除 |
| 技能（Skill） | 输入 `/` 弹出技能与提示词命令列表（键盘上下选择，Enter/Tab 补全），也可点 ⚡ 按钮；自动扫描多种主流存放路径，详见下文 |
| 改动面板 | 会话右侧显示「本会话修改的文件」与「全部改动」，点击查看 diff，可放弃修改或直接提交。合并 / 变基 / cherry-pick / 回滚停在冲突上时，改动面板与「改动」页顶部出现操作条：冲突文件置顶并标出仍含冲突标记的文件，右键可「标记为已解决」「采用我方 / 对方」（变基时我方是变基目标、对方是正在应用的提交，菜单中会注明）；在编辑器中改完后点「继续」，会暂存冲突文件、可修改提交信息并继续，后续提交再次冲突时停下提示；变基、cherry-pick、回滚还可「跳过」当前提交，任一操作都可「中止」。会话面板中还可「交给 AI 解决」，由当前会话的 Agent 只改冲突文件，完成后再点继续 |
| AI 提交信息 | 提交对话框中点「AI 生成」，由 Claude Code、Codex 或 Antigravity 以只读方式阅读全部改动（含未跟踪文件）与最近提交记录后撰写提交信息，可随时停止、生成后可修改；「设置 → AI 提交信息」可选择 Agent、模型并自定义系统提示词 |
| 文件浏览与编辑 | 仓库、工作区页的「文件」标签：左侧文件树（按需加载，`.gitignore` 忽略的文件淡显，改动文件按 Git 状态着色、含改动的文件夹带圆点；工作区下各仓库目录显示分支），右侧多标签编辑器（CodeMirror 6，按文件名自动加载语法高亮，查找替换、括号匹配、折叠、多光标，自动识别缩进）。单击文件为预览标签（斜体，下一次单击会替换），双击或开始编辑即固定；打开的标签、展开的目录在切换页面和重启应用后保留。保存时保持原编码（UTF-8 / 带 BOM / UTF-16 / GB18030）和换行符（LF/CRLF）。未修改的文件在磁盘上被改动（例如 AI 会话）时自动刷新；若有未保存修改则提示「重新加载 / 用我的版本覆盖」，保存时若磁盘版本已变也会先确认。右键可新建文件/文件夹、重命名（可含 `/` 移动）、删除、复制路径、在文件管理器或终端中打开；「改动」列表中双击文件或右键「打开文件」可直接编辑。图片可预览，二进制与超过 8 MB 的文件不在编辑器中打开 |
| 集成终端 | 仓库、工作区页的「终端」标签：在仓库目录或工作区目录（「+」可选工作区内任一仓库，工作区仓库切换栏右键「在终端中打开」）启动 Shell；多标签，每个标签可任意向右/向下拆分窗格，拖动分隔条调整大小（双击还原等分）。切换页面或仓库时终端保持运行、内容保留。Shell 默认 Windows 为 PowerShell 7（`pwsh`，没有则 `powershell`），macOS/Linux 为 `$SHELL`，可在「设置 → 终端」修改；同处可设置字体与字号（支持 Nerd Font 等任意已安装字体，可填多个回退字体，修改后已打开的终端立即生效） |
| 运行项目 | 为仓库配置启动项目的命令（名称、命令、相对仓库根目录的运行目录；多行命令逐行执行），可手动填写，也可点「AI 生成」由 Claude Code / Codex / Antigravity 以只读方式阅读构建文件与 README 后给出（按锁文件选择包管理器，Windows 下按 PowerShell 语法），检查后保存。页面右上角「运行」只有一条命令时直接运行，多条时弹出列表，下拉箭头可编辑；点击后新建一个终端标签（绿色 ▶），用设置中的 Shell 非交互地执行命令（PowerShell `-Command`、bash/zsh `-lc`），并自动切到终端；命令结束后输出保留，按 Enter 重新运行。运行中的命令可停止：再次点击按钮（只有一条命令时按钮变为「停止」）、下拉列表、运行标签上的 ■ 或右键「停止」，先发送 Ctrl+C 让项目正常退出，3 秒内未退出则结束整个进程树（Windows 用 `taskkill /T`，macOS/Linux 结束进程组）；关闭运行标签同样会结束其进程树。命令保存在仓库上，工作树与工作区继承所属仓库的配置，各自在自己的目录中运行（工作区中每个仓库的命令在其工作树目录运行）。终端工具栏的 ▶ 也可选择运行或停止，运行标签右键可「停止」「重新运行」（会先停止再在原位置重新启动） |
| 外观主题 | 支持「深色」「浅色」「跟随系统」三种主题模式：可在左侧栏底部一键切换深浅模式（右键可直接选择三种模式），或在「设置 → 外观主题」中实时预览并保存；同步应用于界面、代码编辑器、集成终端、Mermaid 图表与原生窗口标题栏 |

### 界面快捷键

应用内「设置 → 快捷键」列出全部快捷键（可搜索），只显示当前系统的按键。

| 快捷键（Windows / Linux） | macOS | 作用 |
|---|---|---|
| `Ctrl+B` | `⌘B` | 展开 / 收起左侧栏 |
| `Ctrl+Alt+B` | `⌘⌥B` | AI 会话视图中展开 / 收起右侧边栏（「标签页」布局下为会话页右侧的改动面板） |
| `Ctrl+Shift+M` | `⌘⇧M` | 最大化 / 还原右侧边栏（「会话优先」布局） |

### 终端快捷键

| 快捷键（Windows / Linux） | macOS | 作用 |
|---|---|---|
| ``Ctrl+` `` | ``⌃` `` | 显示终端 / 返回上一个标签页 |
| `Alt+Shift+=`、`Ctrl+Shift+D` | `⌘D`、`⌥⇧=` | 向右拆分 |
| `Alt+Shift+-`、`Ctrl+Shift+E` | `⌘⇧D`、`⌥⇧-` | 向下拆分 |
| `Alt+方向键` | `⌘⌥方向键` | 切换到相邻窗格 |
| `Alt+Shift+方向键` | `⌥⇧方向键` | 调整窗格大小 |
| `Ctrl+Shift+Enter` | `⌘⇧↩` | 最大化 / 还原当前窗格 |
| `Ctrl+Shift+W` | `⌘W` | 关闭当前窗格（Shell 正常退出也会自动关闭） |
| `Ctrl+Shift+T` | `⌘T` | 在当前目录新建终端标签 |
| `Ctrl+Tab`、`Ctrl+PageDown/PageUp` | `⌃Tab` | 切换终端标签 |
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | `⌘C` / `⌘V` | 复制 / 粘贴；Windows 下有选区时 `Ctrl+C` 复制，`Ctrl+V` 粘贴 |

### 文件编辑快捷键

| 快捷键（Windows / Linux） | macOS | 作用 |
|---|---|---|
| `Ctrl+P` | `⌘P` | 按文件名模糊搜索并打开 |
| `Ctrl+S` / `Ctrl+Shift+S` | `⌘S` / `⌘⇧S` | 保存当前文件 / 保存全部 |
| `Ctrl+W` | `⌘W` | 关闭当前文件标签（有未保存修改时询问） |
| `Ctrl+Tab`、`Ctrl+PageDown/PageUp` | `⌃Tab` | 切换文件标签 |
| `Ctrl+F`，`F3` / `Shift+F3` | `⌘F`，`⌘G` / `⌘⇧G` | 查找与替换（面板内可替换），下一个 / 上一个 |
| `Ctrl+Alt+G` | `⌘⌥G` | 跳转到行 |
| `Alt+Z` | `⌥Z` | 切换自动换行 |
| 文件树中 `F2` / `Delete` / 方向键 / `Enter` | 同左 | 重命名 / 删除 / 移动选中 / 打开 |

### 会话改动如何识别

1. 解析 Agent 的结构化输出：Claude 的 `Edit/Write/MultiEdit/NotebookEdit`，Codex 的 `file_change`，Antigravity ACP 的 `tool_call_update`（`diff` / `locations`）；
2. 每轮对话前后对作用域内所有工作树做 `git status` 指纹快照（状态 + mtime + 大小），把通过 shell 命令（`sed`、`printf >>` 等）改动的文件也归入本会话。

### 附件如何传给 Agent

粘贴/拖入的数据保存到应用数据目录 `attachments/<会话>/`（删除会话时一并清理），从磁盘选择的文件直接引用原路径。提示词末尾附上 `<attachments>` 块列出各文件的绝对路径；Claude Code 与 Antigravity 额外以 `--add-dir` 授权读取附件所在目录，Codex 的图片作为 `localImage` 原生传入，Antigravity 的图片在 ACP 声明支持时作为 `image` ContentBlock 原生传入。

### Agent 中途提问

Agent 需要你做决定时可以在一轮中途停下提问：对话中出现问题卡片（选项可单选或多选，允许时也可直接输入回答），提交后本轮带着回答继续；等待回答时会话列表中的状态点变为黄色。一轮结束前未回答的问题会标为「未回答」。

- **Claude Code**：以 `--input-format stream-json --permission-prompt-tool stdio` 运行，提示词作为 stream-json 用户消息写入 stdin，stdin 保持打开直到本轮结束；`AskUserQuestion` 的权限请求（`can_use_tool`）显示为问题卡片，回答通过 `updatedInput.answers` 返回。其他工具的权限请求照旧拒绝，与 `-p` 未设置权限提示工具时一致。
- **Codex**：会话通过 `codex app-server`（stdio 上的 JSON-RPC）运行，而不是 `codex exec`：每轮启动一个 app-server，`initialize` 后 `thread/start` 或 `thread/resume`，再 `turn/start`，`turn/completed` 后关闭 stdin。`request_user_input` 工具由 `-c features.collaboration_modes=true -c features.default_mode_request_user_input=true` 开启，`turn/start` 明确传入默认协作模式（`collaborationMode: {mode: "default"}`，使用 Codex 内置的默认模式说明）；app-server 的配置警告显示在对话中，但只列出 Orion 自己打开的开发中功能的那条提醒不显示，它的 `item/tool/requestUserInput` 请求显示为问题卡片。模型也可能用不阻塞本轮的 `request_user_input_async` 提问（`agentMessage` 带 `delivery: "async"` 与 `questions`）：同样显示为卡片，本轮仍在运行时回答通过 `turn/steer` 送入本轮，本轮结束后回答作为下一条消息发送；发了别的消息之后，这张卡片就不再可答。AI 提交信息与运行命令生成仍使用 `codex exec`。
- **Antigravity**：会话通过官方 `agy acp`（ACP v1 stdio JSON-RPC）运行：每轮启动 `agy acp`，`initialize` 时声明 `elicitation.form` 能力，随后 `session/new` 或 `session/resume`，通过 `session/set_config_option` 应用执行模式、模型与思考强度后发起 `session/prompt`，完成后关闭 stdin。`elicitation/create`（及旧版 `agy acp` 退化为 `session/request_permission` 的交互式多选）显示为问题卡片；常规工具权限请求按 Orion 的三档权限策略自动裁决。AI 提交信息与运行命令生成使用 `agy --input-format stream-json --output-format stream-json --mode plan --disable-slash-commands`。

### 技能扫描路径

技能为 `<目录>/<名称>/SKILL.md`（读取 frontmatter 中的 `name`/`description`，支持多一层分类目录），提示词命令为 `<目录>/<名称>.md`（子目录形成 `ns:name`，Copilot 的 `*.prompt.md`、Gemini 的 `*.toml` 亦可）。同名时按以下顺序取第一个：

| 层级 | 路径 |
|---|---|
| 项目（会话目录、工作区内各仓库及其上级目录，至用户主目录为止） | `.claude/skills` `.claude/commands` `.agents/skills` `.codex/skills` `.codex/prompts` `.github/skills` `.github/prompts` `.cursor/skills` `.cursor/commands` `.opencode/skill(s)` `.opencode/command` `.gemini/skills` `.gemini/commands` |
| 用户 | `~/.claude/skills` `~/.claude/commands`（遵循 `CLAUDE_CONFIG_DIR`）、`~/.agents/skills`、`$CODEX_HOME/skills` `$CODEX_HOME/prompts`、`/etc/codex/skills`、`~/.copilot/skills`、`~/.cursor/skills` `~/.cursor/commands`、`~/.config/opencode/skill(s)` `~/.config/opencode/command`、`~/.gemini/skills` `~/.gemini/commands` `~/.gemini/config/skills` `~/.gemini/antigravity/skills` |
| 自定义 | 「设置 → 技能目录」中填写的目录（目录本身含 SKILL.md 则视为单个技能） |
| 插件 | Claude：`~/.claude/plugins/installed_plugins.json` 记录的安装目录下的 `skills/`、`commands/`；Antigravity：`~/.gemini/config/plugins/<插件>/skills/`，以 `插件:名称` 命名 |

以 `/名称 参数` 开头的消息在发送时展开，与 CLI 本身是否认识该目录无关，因此 Claude Code、Codex 和 Antigravity 都能用任一位置的技能：技能展开为「读取该 SKILL.md 并按其执行」的指令（目录不在工作目录内时，Claude 与 Antigravity 以 `--add-dir` 授权读取）；命令展开为文件正文，替换 `$ARGUMENTS`、`$1`…`$9`、`{{args}}`，无占位符时把参数附在末尾。会话记录里仍显示原始输入。

### Agent 调用方式

每轮对话启动一次非交互 CLI 进程并续接 Agent 自身的会话：

| 权限 | Claude Code | Codex | Antigravity |
|---|---|---|---|
| 只读/规划 | `claude -p --output-format stream-json --verbose --permission-mode plan` | `codex app-server`（`sandbox: "read-only"`） | `agy acp --sandbox`（ACP `mode: "plan"`，仅放行只读请求） |
| 可编辑（默认） | `--permission-mode acceptEdits` | `codex app-server`（`sandbox: "workspace-write"`） | `agy acp --sandbox`（ACP `mode: "auto"` / `"accept-edits"`，工作区内编辑放行） |
| 完全访问 | `--permission-mode bypassPermissions` | `codex app-server`（`sandbox: "danger-full-access"`） | `agy acp --dangerously-skip-permissions` |
| 快速模式 | `--settings {"fastMode":true}`（关闭时 `false`） | `turn/start` 传 `serviceTier: "fast"` | 当前 CLI 无等价服务层级（若未来 ACP 暴露 `speed` 选项则自动启用） |

模型列表按 CLI 实际使用的供应商实时获取（参考 [magpie](https://github.com/yetone/magpie)），10 分钟缓存，选择器内可刷新：

| | 来源 |
|---|---|
| Codex 自定义供应商 | `config.toml` 中 `model_provider`（含 `profile`）指向的 `[model_providers.x]`：`{base_url}/models`，带 `env_key` / `http_headers` / `query_params` |
| Codex + ChatGPT 登录 | `chatgpt.com/backend-api/codex/models?client_version=<codex --version>`（与 Codex CLI 自己拉取的相同），失败时读 `~/.codex/models_cache.json` |
| Codex + API Key / Ollama / LM Studio | `api.openai.com/v1/models`（只保留对话模型）/ 本地 `/v1/models` |
| Claude 第三方供应商 | `ANTHROPIC_BASE_URL`（环境变量或 `settings.json` 的 `env`）下的 `/v1/models`，按 Claude Code 的方式带 `ANTHROPIC_AUTH_TOKEN`/`ANTHROPIC_API_KEY`；`ANTHROPIC_MODEL` 等配置的模型排在前面 |
| Claude 订阅登录 | 别名 opus/sonnet/haiku + `~/.claude.json` 中 Anthropic 告知该账户的额外模型 + models.dev 的 anthropic 目录（不会用订阅凭据调用 Anthropic API） |
| Antigravity | 运行 `agy models` 解析并归并各模型及其支持的思考强度等级，失败时回退探测 `agy acp` 的 `configOptions`；默认模型读 `~/.gemini/antigravity-cli/settings.json` |

续聊：Claude 使用 `--resume <session_id>`，Codex 使用 `thread/resume`，Antigravity 使用 ACP `session/resume`。提示词通过 stdin 传入。
macOS/Linux 下应用会读取登录 Shell 的 `PATH`，因此从 Finder/启动器打开也能找到 `claude`/`codex`/`agy`；也可在设置中填写完整路径。

## 开发

前置：Rust（stable）、Node 18+、Git 2.31+，以及 [Tauri 系统依赖](https://tauri.app/start/prerequisites/)。

```bash
npm install
npm run tauri dev       # 开发模式
npm run tauri build     # 打包安装包
cd src-tauri && cargo test   # 后端单元测试（图谱布局、Agent 输出解析等）
```

## 目录结构

```
src-tauri/src
├── lib.rs / commands.rs     Tauri 命令
├── store.rs                 状态持久化（应用数据目录 state.json + sessions/*.jsonl）
├── proc.rs                  进程/PATH 处理（Windows 不弹黑框）
├── repos.rs / workspace.rs  仓库导入克隆、工作区
├── worktrees.rs             仓库已有工作树的管理（列表、新建、删除、锁定、移动、清理、加入工作区）
├── open.rs                  外部程序打开
├── git/                     git CLI 封装：status、branches(操作)、log + graph(车道布局)、diff
└── agent/                   会话管理与 Claude / Codex 流式输出解析
src
├── lib/                     类型、API、zustand 状态
├── components/              侧边栏、对话框、Diff、Markdown 等
└── views/                   仓库/工作区页、会话、改动面板、分支与历史
```
