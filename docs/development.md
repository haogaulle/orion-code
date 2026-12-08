# 开发与架构指南

本文档面向开发者与贡献者，介绍 Orion Code 的技术栈、本地构建与测试方法，以及核心代码目录结构。

---

## 技术栈

| 层级 | 核心技术 |
|---|---|
| **桌面壳与后端** | Rust · Tauri 2 · Tokio · `portable-pty` · `encoding_rs` |
| **前端框架** | React 19 · TypeScript · Vite 7 · Zustand |
| **编辑与终端** | CodeMirror 6 · xterm.js 6 · Mermaid 11 |

---

## 本地开发与构建

### 前置依赖

- **Rust**（stable 工具链）
- **Node.js** 18+
- **Git** 2.31+
- **[Tauri 2 系统依赖](https://tauri.app/start/prerequisites/)**（Windows WebView2 / macOS Xcode CLT / Linux WebKitGTK 等）

### 常用命令

```bash
# 安装前端依赖
npm install

# 启动开发模式（前后端热重载）
npm run tauri dev

# 仅执行前端类型检查与构建
npm run build

# 打包发布安装包（NSIS / MSI / DMG / AppImage 等）
npm run tauri build

# 运行 Rust 后端单元测试（提交图谱车道布局、Agent 流式输出解析等）
cd src-tauri && cargo test
```

---

## 目录结构

```text
src-tauri/src
├── main.rs / lib.rs         应用入口与 Tauri 插件初始化
├── commands.rs              暴露给前端的 Tauri Commands
├── store.rs                 状态持久化（应用数据目录 state.json + sessions/*.jsonl）
├── error.rs                 统一错误类型定义
├── proc.rs                  子进程启动、登录 Shell PATH 解析与 Windows 无黑框封装
├── repos.rs                 仓库导入与带进度的 Git 克隆
├── workspace.rs             多仓库原地工作区管理（AGENTS.md / CLAUDE.md / .code-workspace）
├── worktrees.rs             Git Worktree 管理（列表、新建、删除、锁定、移动、prune/repair、加入工作区）
├── files.rs                 文件树遍历、读写、编码/换行符保持与外部变更检测
├── terminal.rs              基于 portable-pty 的集成终端与运行配置进程树管理
├── open.rs                  外部程序（VS Code / 文件管理器 / 自定义命令）打开
├── git/                     Git CLI 封装
│   ├── mod.rs               通用命令执行与路径处理
│   ├── status.rs            工作区状态与改动指纹快照
│   ├── branches.rs          分支/标签/stash/远程操作
│   ├── op.rs                merge / rebase / cherry-pick / revert 冲突状态解析与推进
│   ├── log.rs               提交日志查询
│   ├── graph.rs             提交历史图谱车道布局算法
│   └── diff.rs              工作区与提交 Diff 提取
└── agent/                   多 AI Agent 编排引擎
    ├── mod.rs               会话生命周期、权限策略、改动识别与流式转发
    ├── claude.rs            Claude Code stream-json 协议与交互式提问
    ├── codex.rs             Codex app-server JSON-RPC 协议、异步提问与 steer
    ├── antigravity.rs       Antigravity (agy) ACP v1 JSON-RPC 协议与 elicitation
    ├── models.rs            各供应商实时模型列表发现与缓存
    ├── effort.rs            思考强度与快速模式映射
    ├── skills.rs            多生态 Skill / Prompt 扫描与展开
    ├── attach.rs            剪贴板图片与文件附件存储管理
    ├── resume.rs            工作树移动时的会话记录迁移
    ├── commitmsg.rs         AI 只读生成 Git 提交信息
    ├── runcmd.rs            AI 只读分析并生成项目运行配置
    ├── oneshot.rs           单次只读 Agent 调用封装
    └── item.rs              统一聊天消息与工具调用数据模型

src
├── App.tsx / main.tsx       应用根组件与入口
├── lib/                     类型定义、Tauri API 封装、Zustand 状态、快捷键、主题与终端状态
├── components/              侧边栏、设置/提交/工作区/工作树对话框、CodeMirror 编辑器、Diff、Markdown、Mermaid、技能菜单、提问卡片、运行配置等
├── views/                   仓库/工作树/工作区视图、AI 会话、改动面板、分支与提交图谱、文件视图、集成终端等
└── styles/                  深浅色主题变量与界面样式
```
