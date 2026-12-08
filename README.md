<div align="center">

<img src="src-tauri/icons/icon.png" width="96" height="96" alt="Orion Code Logo" />

# Orion Code

**为多 Agent 时代打造的本地 AI 编程工作台**

原生 Rust + Tauri 2 驱动 · 统一编排 **Claude Code** / **Codex** / **Antigravity** · 原地多仓库工作区 · Git Worktree 并行开发

<p>
  <a href="https://github.com/haogaulle/orion-code/releases"><img src="https://img.shields.io/github/v/release/haogaulle/orion-code?style=flat-square&color=3b6cf0&label=Release" alt="Release" /></a>
  <img src="https://img.shields.io/badge/Tauri_2-Rust_%2B_React_19-151923?style=flat-square&logo=tauri&logoColor=7aa2ff" alt="Tauri 2 + Rust + React 19" />
  <img src="https://img.shields.io/badge/Agents-Claude_Code_%7C_Codex_%7C_Antigravity-151923?style=flat-square&labelColor=262b39&color=e8a87c" alt="Supported Agents" />
  <img src="https://img.shields.io/badge/Platform-Windows_%7C_macOS_%7C_Linux-151923?style=flat-square&color=2ea043" alt="Platform" />
</p>

<p>
  <a href="#为什么选择-orion-code">为什么选择 Orion Code</a> ·
  <a href="#核心亮点">核心亮点</a> ·
  <a href="#多-agent-能力矩阵">多 Agent 矩阵</a> ·
  <a href="#快速开始">快速开始</a> ·
  <a href="#文档导航">技术文档</a>
</p>

</div>

---

## 为什么选择 Orion Code？

当你每天同时使用 **Claude Code**、**Codex** 或 **Antigravity** 处理多个分支与多个仓库时，传统终端很快就会变成一团乱麻：会话散落在不同窗口、分不清哪轮对话改了哪些文件、跨仓协作要手动拼路径、不同 CLI 的技能目录互不相通。

**Orion Code 把这些痛点收束进一个轻量、原生的桌面工作台：**

- **零绑定、直连本机 CLI**：不做 API 中转、不收取额外费用，直接复用你本机已登录的 `claude`、`codex`、`agy` 及自定义供应商配置。
- **并行开发一等公民**：原生围绕「多仓库工作区 × Git Worktree」设计，多任务并行互不串线，切换上下文只需一次点击。
- **AI 与 Git 深度闭环**：从会话流、精准追踪本轮改动、交互式解冲突到 AI 生成提交信息，每一步都在同一视图中无缝完成。
- **Rust 原生性能**：基于 Tauri 2 + Rust 构建，数万提交的 Git 图谱丝滑滚动，拒绝 Electron 内存膨胀。

---

## 核心亮点

<table>
  <tr>
    <td width="50%" valign="top">
      <h3>🤖 三大 AI Agent 统一编排</h3>
      <ul>
        <li>原生支持 <b>Claude Code</b>、<b>Codex</b> 与 <b>Antigravity (<code>agy</code>)</b></li>
        <li>流式呈现回复、工具调用、编辑 Diff、待办与 Token / 费用</li>
        <li>实时拉取官方与第三方模型，自由切换<b>思考强度</b>与<b>快速模式 (⏩)</b></li>
        <li>支持重启续聊、<b>Agent 中途交互式提问卡片</b>、剪贴板粘贴图片与拖拽附件</li>
      </ul>
    </td>
    <td width="50%" valign="top">
      <h3>🗂️ 零侵入多仓库工作区</h3>
      <ul>
        <li>任意仓库与 Worktree <b>原地组合</b>，绝不移动现有目录</li>
        <li>自动维护 <code>AGENTS.md</code> / <code>CLAUDE.md</code> 与 <code>.code-workspace</code></li>
        <li>每轮对话自动向 Agent 授权全部成员目录，轻松实现跨仓读写与联调</li>
        <li>同一工作树可复用到多个工作区，删除工作区不伤及任何源码目录</li>
      </ul>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>🌿 Git Worktree 一等公民</h3>
      <ul>
        <li>侧栏「工作区 / 工作树 / 仓库」三栏并存，支持分类<b>置顶</b>与快速筛选</li>
        <li>每个 Worktree 都是完整独立工作单元：专属 AI 会话、文件、终端与历史</li>
        <li>一站式创建、锁定、移动、<code>prune</code> / <code>repair</code> 与加入工作区</li>
        <li>移动目录时自动迁移会话记录与工作区引用，上下文不断档</li>
      </ul>
    </td>
    <td width="50%" valign="top">
      <h3>⚡ 全链路 Git 视觉工作流</h3>
      <ul>
        <li>Rust 端计算提交图谱车道 + 虚拟滚动，数万提交流畅浏览</li>
        <li>右侧改动面板实时区分「<b>本会话修改的文件</b>」与全部改动</li>
        <li>合并 / 变基冲突时自动置顶冲突文件，支持一键「<b>交给 AI 解决</b>」</li>
        <li>内置 <b>AI 只读生成提交信息</b>，可按需自定义 Agent、模型与提示词</li>
      </ul>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>🧩 跨 Agent 通用技能（Skills）</h3>
      <ul>
        <li>输入 <code>/</code> 或点击 ⚡ 秒唤技能与提示词命令列表</li>
        <li>自动扫描 Claude、Codex、Cursor、Copilot、OpenCode、Gemini 等生态目录</li>
        <li>发送阶段由 Orion Code 统一展开，<b>一份 <code>SKILL.md</code> 三大 Agent 互通</b></li>
        <li>支持项目 / 用户 / 自定义 / 插件四级优先级与参数占位符替换</li>
      </ul>
    </td>
    <td width="50%" valign="top">
      <h3>🖥️ 内置编辑器、终端与一键运行</h3>
      <ul>
        <li><b>CodeMirror 6</b> 多标签编辑器：语法高亮、原编码/换行符保持、外部改动自动同步</li>
        <li><b>持久化多窗格终端</b>：自由拆分、切换页面后台保活、支持 Nerd Font</li>
        <li><b>一键运行项目</b>：支持 <b>AI 自动生成</b>启动命令，停止时安全清理整个进程树</li>
        <li>「会话优先 / 标签页」双布局，深色 / 浅色 / 跟随系统全界面联动</li>
      </ul>
    </td>
  </tr>
</table>

---

## 工作流一览

```mermaid
flowchart LR
    subgraph Context["工作上下文（原地无侵入）"]
        W["🗂️ 多仓库工作区"]
        WT["🌿 独立 Git Worktree"]
        R["📦 本地仓库"]
    end

    subgraph Workbench["Orion Code 原生工作台"]
        Chat["💬 AI 会话 · 中途提问 · 附件"]
        Skills["🧩 通用 /Skills 跨生态展开"]
        Git["⚡ 提交图谱 · 本会话改动 · AI 解冲突"]
        Dev["🖥️ CodeMirror 6 · 拆分终端 · 一键运行"]
    end

    subgraph CLIs["本机已登录 CLI（零中转）"]
        C1["Claude Code"]
        C2["Codex"]
        C3["Antigravity (agy)"]
    end

    Context --> Workbench
    Workbench <--> CLIs
```

---

## 多 Agent 能力矩阵

| 能力 | Claude Code | Codex | Antigravity (`agy`) |
|---|:---:|:---:|:---:|
| **底层交互协议** | `stream-json` (stdio) | `codex app-server` (JSON-RPC) | `agy acp` v1 (JSON-RPC) |
| **三档权限策略**（规划 / 可编辑 / 完全访问） | ✅ | ✅ | ✅ |
| **跨仓多目录工作区授权** | ✅ | ✅ | ✅ |
| **Agent 中途交互式提问卡片** | ✅ | ✅（含异步 steer） | ✅ |
| **实时模型列表 & 思考强度控制** | ✅ | ✅ | ✅ |
| **快速模式（⏩）** | ✅ | ✅ | ⏳ 随 CLI 支持自动启用 |
| **重启后会话续聊** | ✅ | ✅ | ✅ |
| **通用 `/Skills` · 图片附件 · AI 提交 / 运行配置** | ✅ | ✅ | ✅ |

> 协议细节、模型拉取来源与改动识别原理详见 👉 **[AI Agent 集成技术规范](docs/agent-integration.md)**

---

## 快速开始

### 前置准备

- **Git** `2.31+`
- 至少安装并登录以下任意一个本地 AI CLI：
  - [Claude Code](https://docs.anthropic.com/en/docs/claude-code)（`claude`）
  - [OpenAI Codex CLI](https://github.com/openai/codex)（`codex`）
  - Antigravity CLI（`agy`）

> macOS / Linux 下 Orion Code 启动时会自动继承登录 Shell 的 `PATH`，无需额外配置；也可在应用内「设置」中自定义 CLI 路径。

### 方式一：下载安装包

前往 **[GitHub Releases](https://github.com/haogaulle/orion-code/releases)** 下载最新版本安装即可使用（当前发布流水线提供 Windows `.exe` / `.msi` 安装包；macOS / Linux 请参考下方源码构建）。

### 方式二：从源码运行 / 打包

需要 **Rust (stable)**、**Node.js 18+** 及 [Tauri 2 系统依赖](https://tauri.app/start/prerequisites/)：

```bash
git clone https://github.com/haogaulle/orion-code.git
cd orion-code
npm install

# 开发模式启动
npm run tauri dev

# 打包当前平台安装包
npm run tauri build
```

---

## 文档导航

为保持首页简洁，详细的功能说明、底层协议与开发文档均沉淀在 [`docs/`](docs/) 目录中：

| 文档 | 内容概览 |
|---|---|
| **[功能详解](docs/features.md)** | 多仓库工作区机制、Worktree 管理与会话迁移、Git 图谱与冲突解决、编辑器、终端与运行配置 |
| **[AI Agent 集成技术规范](docs/agent-integration.md)** | Claude Code / Codex / Antigravity 调用协议、权限矩阵、模型发现来源、中途提问、改动识别与附件传递 |
| **[技能（Skill）与提示词命令](docs/skills.md)** | 跨生态扫描路径表、优先级规则、`SKILL.md` 与参数占位符展开规范 |
| **[快捷键速查](docs/shortcuts.md)** | 界面、集成终端与文件编辑全量快捷键（Windows / Linux / macOS） |
| **[开发与架构指南](docs/development.md)** | 技术栈、本地开发与测试命令、Rust 后端与 React 前端目录结构 |

---

## 致谢与参与

- 模型列表按 CLI 实际供应商实时获取的方案参考了 [magpie](https://github.com/yetone/magpie)。
- 如果 Orion Code 提升了你的日常 AI 编程效率，欢迎点亮一颗 ⭐ **Star**，也欢迎提交 Issue 反馈建议或发起 Pull Request 一起共建！
