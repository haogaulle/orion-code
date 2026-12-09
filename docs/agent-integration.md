# AI Agent 集成技术规范

本文档说明 Orion Code 如何与本地 **Claude Code**、**Codex** 和 **Antigravity (`agy`)** CLI 集成，涵盖进程调用协议、权限矩阵、模型发现、思考强度与快速模式、Agent 中途提问、会话改动识别以及附件传递机制。

---

## Agent 调用方式

每轮对话启动一次非交互 CLI 进程，并自动续接 Agent 自身的会话状态：

| 维度 | Claude Code | Codex | Antigravity (`agy`) |
|---|---|---|---|
| **只读 / 规划** | `claude -p --output-format stream-json --verbose --permission-mode plan` | `codex app-server`（`sandbox: "read-only"`） | `agy acp --sandbox`（ACP `mode: "plan"`，仅放行只读请求） |
| **可编辑（默认）** | `--permission-mode acceptEdits` | `codex app-server`（`sandbox: "workspace-write"`） | `agy acp --sandbox`（ACP `mode: "auto"` / `"accept-edits"`，工作区内编辑放行） |
| **完全访问** | `--permission-mode bypassPermissions` | `codex app-server`（`sandbox: "danger-full-access"`） | `agy acp --dangerously-skip-permissions` |
| **思考强度** | `--effort <level>` | `turn/start` 参数 `effort` | ACP `thought_level` 配置项 |
| **快速模式** | `--settings {"fastMode":true\|false}` | 开启时 `turn/start` 传 `serviceTier: "fast"`；关闭时仅在 `config.toml` 配置了 `service_tier` 时传 `"default"` 覆盖 | 当前 CLI 无等价服务层级（UI 自动隐藏；若未来 ACP 暴露 `speed` 选项则自动启用） |
| **会话续聊** | `--resume <session_id>` | `thread/resume` | ACP `session/resume` |
| **单次只读任务**（AI 提交信息 / 运行命令） | 只读流式调用 | `codex exec` | `agy --input-format stream-json --output-format stream-json --mode plan --disable-slash-commands` |

> **说明**
> - 提示词统一通过 `stdin` 传入，避免命令行参数长度和转义问题。
> - macOS / Linux 下应用启动时会读取登录 Shell 的 `PATH`，因此从 Finder 或应用启动器打开同样可以找到 `claude` / `codex` / `agy`；也可在「设置」中手动指定各 CLI 的完整可执行文件路径。
> - Windows 下隐藏控制台子进程窗口，不弹出黑框。

### 思考强度与快速模式细节

- **思考强度**：每个会话均明确传递思考强度，可选等级取自各 CLI 官方模型信息：
  - **Claude Code**：通过 stream-json 协议的 `initialize` 返回各模型支持的等级。
  - **Codex**：取自模型目录的 `supported_reasoning_levels`。
  - **Antigravity**：取自 `agy models` / ACP `configOptions`。
- **快速模式（⏩）**：
  - 模型是否支持取自 Claude Code `initialize` 的 `supportsFastMode` 与 Codex 模型目录的 `service_tiers`。
  - Claude Code 每次均通过 `--settings {"fastMode":true|false}` 覆盖 `settings.json` 中的 `fastMode`；当回传的 `fast_mode_state` 为冷却或未生效时，按钮会变淡并给出提示。
- 新会话的默认 Agent、默认模型、思考强度与快速模式均可在「设置 → 新会话默认值」中按 Agent 独立配置。

---

## 实时模型列表发现

模型列表根据各 CLI 实际配置的供应商实时拉取（参考 [magpie](https://github.com/yetone/magpie)），本地缓存 10 分钟，模型选择器内支持手动刷新：

| 场景 | 获取来源 |
|---|---|
| **Codex 自定义供应商** | 读取 `config.toml` 中 `model_provider`（含 `profile`）指向的 `[model_providers.x]`，请求 `{base_url}/models`，自动携带 `env_key` / `http_headers` / `query_params` |
| **Codex + ChatGPT 登录** | 请求 `chatgpt.com/backend-api/codex/models?client_version=<codex --version>`（与 Codex CLI 自身拉取方式一致），失败时回退读取 `~/.codex/models_cache.json` |
| **Codex + API Key / Ollama / LM Studio** | 请求 `api.openai.com/v1/models`（仅保留对话模型）或本地 `/v1/models` |
| **Claude 第三方供应商** | 请求 `ANTHROPIC_BASE_URL`（环境变量或 `settings.json` 的 `env`）下的 `/v1/models`，按 Claude Code 规范携带 `ANTHROPIC_AUTH_TOKEN` / `ANTHROPIC_API_KEY`；`ANTHROPIC_MODEL` 等显式配置的模型排在前面 |
| **Claude 订阅登录** | 别名 `opus` / `sonnet` / `haiku` + `~/.claude.json` 中 Anthropic 下发给该账户的额外模型 + `models.dev` 的 Anthropic 目录（不会使用订阅凭据调用 Anthropic API） |
| **Antigravity** | 运行 `agy models` 解析并归并各模型及其支持的思考强度等级，失败时回退探测 `agy acp` 的 `configOptions`；默认模型读取 `~/.gemini/antigravity-cli/settings.json` |

---

## Agent 中途提问机制

当 Agent 在执行过程中需要用户做出决策时，可以在当前轮次中途停下并展示交互式问题卡片（支持单选、多选以及自由文本输入）；提交回答后本轮携带答案继续执行。等待用户回答期间，会话列表中的状态指示点会变为黄色；一轮结束前仍未回答的问题会标记为「未回答」。

各 Agent 的底层协议实现如下：

- **Claude Code**：
  - 以 `--input-format stream-json --permission-prompt-tool stdio` 运行，提示词作为 stream-json 用户消息写入 `stdin`，并保持 `stdin` 打开直到本轮结束。
  - 当收到 `AskUserQuestion` 的权限请求（`can_use_tool`）时渲染为问题卡片，用户提交的答案通过 `updatedInput.answers` 回传。
  - 其他工具的权限请求照旧拒绝，保持与 `-p` 未设置权限提示工具时的行为一致。
- **Codex**：
  - 会话通过 `codex app-server`（基于 stdio 的 JSON-RPC）运行而非 `codex exec`：每轮启动一个 `app-server`，依次执行 `initialize` → `thread/start` 或 `thread/resume` → `turn/start`，待 `turn/completed` 后关闭 `stdin`。
  - 通过 `-c features.collaboration_modes=true -c features.default_mode_request_user_input=true` 启用 `request_user_input` 工具，并在 `turn/start` 明确传入默认协作模式 `collaborationMode: {mode: "default"}`（使用 Codex 内置默认模式说明）。
  - `app-server` 的常规配置警告会显示在对话中，但仅提示 Orion 自己启用的开发中功能的那条警告会被过滤。
  - 阻塞式提问 `item/tool/requestUserInput` 渲染为问题卡片；非阻塞式异步提问 `request_user_input_async`（`agentMessage` 携带 `delivery: "async"` 与 `questions`）同样渲染为卡片——若本轮仍在运行，回答通过 `turn/steer` 注入本轮，若本轮已结束则作为下一条消息发送；一旦用户发送了其他消息，该卡片即置为不可再答。
- **Antigravity**：
  - 会话通过官方 `agy acp`（ACP v1 stdio JSON-RPC）运行：每轮启动 `agy acp`，`initialize` 阶段声明 `elicitation.form` 能力，随后执行 `session/new` 或 `session/resume`，通过 `session/set_config_option` 应用执行模式、模型与思考强度后发起 `session/prompt`，完成后关闭 `stdin`。
  - `elicitation/create` 请求（以及旧版 `agy acp` 退化为 `session/request_permission` 的交互式多选）渲染为问题卡片；常规工具权限请求按 Orion 的三档权限策略自动裁决。

---

## 会话改动识别原理

Orion Code 结合**结构化事件解析**与 **Git 状态快照**双通道机制，确保「本会话修改的文件」完整准确：

1. **解析 Agent 结构化输出**：
   - Claude Code：`Edit` / `Write` / `MultiEdit` / `NotebookEdit`
   - Codex：`file_change`
   - Antigravity ACP：`tool_call_update`（提取 `diff` / `locations`）
2. **Git 状态指纹快照**：每轮对话前后对作用域内所有工作树（含会话附加的工作目录）执行 `git status` 指纹快照（记录状态 + `mtime` + 文件大小），从而把 Agent 通过 Shell 命令（如 `sed`、`printf >>`、代码生成脚本等）修改的文件也准确归入当前会话。

---

## 会话附加工作目录机制

- 任意会话均可追加已有的仓库、工作树或工作区作为附加工作目录（保存在 `SessionMeta.extraScopes`，一旦添加不可移除，不向磁盘目录写入任何配置文件）。
- 每轮对话自动展开并去重附加目录：
  - 权限与沙箱层复用工作区多目录通路（Claude Code `--add-dir` + `CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD=1`、Codex `writableRoots`、Antigravity `--add-dir` / ACP `additionalDirectories` 及编辑权限放行）；
  - 在发给 CLI 的提示词末尾附加 `<additional_working_directories>` 块，列出附加目录名称、当前分支与绝对路径（不在用户聊天气泡中展示）。

---

## 附件与图片传递机制

- **输入方式**：支持在输入框直接粘贴剪贴板图片（截图、浏览器复制图片），也支持点击 📎 选择本地文件或将文件拖入窗口；发送前展示缩略图并支持逐个移除。
- **存储与生命周期**：剪贴板粘贴或拖入的二进制数据保存到应用数据目录 `attachments/<会话ID>/`（删除会话时一并清理）；从磁盘选择的文件直接引用原始路径。
- **传递给 Agent**：
  - 在提示词末尾附加 `<attachments>` 块，列出所有附件的绝对路径。
  - **Claude Code / Antigravity**：额外通过 `--add-dir` 授权读取附件所在目录。
  - **Codex**：图片作为 `localImage` 原生传入。
  - **Antigravity**：当 ACP 声明支持图片能力时，作为 `image` `ContentBlock` 原生传入。
