# Orion Code

基于 **Rust + Tauri 2 + React** 的本地工作区管理与 AI Agent 开发桌面应用。

## 功能

| 模块 | 说明 |
|---|---|
| 仓库导入 | 选择本地目录（非 Git 目录可一键 `git init`），或通过 Git 链接克隆（实时显示进度） |
| 工作区 | 从一个或多个仓库各拉出一个 `git worktree` 放到同一文件夹下；每个仓库可「新建分支（基于任意分支）」或「检出已有/远程分支」。自动生成 `.code-workspace`（VS Code 多根工作区）和 `AGENTS.md`/`CLAUDE.md`（向 Agent 说明目录结构） |
| 工作树管理 | 集成在「分支与历史」侧栏的「工作树」分组：列出仓库全部 `git worktree`（包括在应用外创建的），显示分支、锁定/失效状态与所属工作区；单击切换查看该工作树的分支与历史。右键可打开、锁定/解锁、移动、移入工作区、删除（可强制、可同时删分支）；分组标题可新建工作树、`prune` 清理失效记录、`repair` 修复链接。分支/标签/提交的右键菜单支持「在新工作树中检出」「基于此新建工作树」，已被其他工作树检出的分支（WT）可双击切换过去。仓库页与工作区页一致：工作区的「分支与历史」顶部为仓库切换栏（显示分支、改动数、ahead/behind，右键可打开、打开源仓库、从工作区移除），下方是同一套分支/历史/工作树视图 |
| 打开方式 | 仓库、工作区、单个工作树都可用 VS Code / ChatGPT / 资源管理器打开；打开方式在「设置」中可自定义（程序 + 参数，`{path}` 占位） |
| 分支管理 | 本地/远程分支与标签列表、ahead/behind、检出、新建、重命名、删除、合并、变基、推送/强推、抓取、拉取、stash；合并/变基冲突状态提示与中止 |
| 提交历史 | Rust 端计算提交图谱车道布局，前端虚拟滚动渲染（可流畅浏览数万提交），支持全部分支/当前分支、提交信息搜索；提交详情含文件列表与差异；右键支持 cherry-pick、revert、reset、打标签、在此建分支 |
| AI 会话 | 在仓库或工作区下与本地 **Claude Code** / **Codex** CLI 会话：流式展示回复、工具调用（命令、编辑 diff、待办）、Token 与费用；会话可续聊（重启应用后依旧）、停止、重命名、删除；可设置权限等级与模型；运行时有状态流光、猎户座星图进度与完成摘要等动效，可在「设置 → 会话动效」中整体或逐项关闭 |
| 改动面板 | 会话右侧显示「本会话修改的文件」与「全部改动」，点击查看 diff，可放弃修改或直接提交 |

### 会话改动如何识别

1. 解析 Agent 的结构化输出：Claude 的 `Edit/Write/MultiEdit/NotebookEdit`，Codex 的 `file_change`；
2. 每轮对话前后对作用域内所有工作树做 `git status` 指纹快照（状态 + mtime + 大小），把通过 shell 命令（`sed`、`printf >>` 等）改动的文件也归入本会话。

### Agent 调用方式

每轮对话启动一次非交互 CLI 进程并续接 Agent 自身的会话：

| 权限 | Claude Code | Codex |
|---|---|---|
| 只读/规划 | `claude -p --output-format stream-json --verbose --permission-mode plan` | `codex exec --json -c sandbox_mode="read-only"` |
| 可编辑（默认） | `--permission-mode acceptEdits` | `-c sandbox_mode="workspace-write" -c approval_policy="never"` |
| 完全访问 | `--permission-mode bypassPermissions` | `--dangerously-bypass-approvals-and-sandbox` |

模型列表按 CLI 实际使用的供应商实时获取（参考 [magpie](https://github.com/yetone/magpie)），10 分钟缓存，选择器内可刷新：

| | 来源 |
|---|---|
| Codex 自定义供应商 | `config.toml` 中 `model_provider`（含 `profile`）指向的 `[model_providers.x]`：`{base_url}/models`，带 `env_key` / `http_headers` / `query_params` |
| Codex + ChatGPT 登录 | `chatgpt.com/backend-api/codex/models?client_version=<codex --version>`（与 Codex CLI 自己拉取的相同），失败时读 `~/.codex/models_cache.json` |
| Codex + API Key / Ollama / LM Studio | `api.openai.com/v1/models`（只保留对话模型）/ 本地 `/v1/models` |
| Claude 第三方供应商 | `ANTHROPIC_BASE_URL`（环境变量或 `settings.json` 的 `env`）下的 `/v1/models`，按 Claude Code 的方式带 `ANTHROPIC_AUTH_TOKEN`/`ANTHROPIC_API_KEY`；`ANTHROPIC_MODEL` 等配置的模型排在前面 |
| Claude 订阅登录 | 别名 opus/sonnet/haiku + `~/.claude.json` 中 Anthropic 告知该账户的额外模型 + models.dev 的 anthropic 目录（不会用订阅凭据调用 Anthropic API） |

续聊：Claude 使用 `--resume <session_id>`，Codex 使用 `codex exec resume <thread_id>`。提示词通过 stdin 传入。
macOS/Linux 下应用会读取登录 Shell 的 `PATH`，因此从 Finder/启动器打开也能找到 `claude`/`codex`；也可在设置中填写完整路径。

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
├── worktrees.rs             仓库已有工作树的管理（列表、新建、删除、锁定、移动、清理、移入工作区）
├── open.rs                  外部程序打开
├── git/                     git CLI 封装：status、branches(操作)、log + graph(车道布局)、diff
└── agent/                   会话管理与 Claude / Codex 流式输出解析
src
├── lib/                     类型、API、zustand 状态
├── components/              侧边栏、对话框、Diff、Markdown 等
└── views/                   仓库/工作区页、会话、改动面板、分支与历史
```
