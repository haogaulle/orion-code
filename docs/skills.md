# 技能（Skill）与提示词命令

Orion Code 内置跨 Agent 的技能与提示词命令系统：在输入框中输入 `/`（或点击 ⚡ 按钮）即可唤起搜索列表，支持键盘上下选择与 `Enter` / `Tab` 补全。

---

## 支持的文件格式

- **技能（Skill）**：`<目录>/<名称>/SKILL.md`，自动解析 YAML frontmatter 中的 `name` 与 `description`，支持多一层分类子目录。
- **提示词命令（Prompt / Command）**：`<目录>/<名称>.md`，子目录自动映射为命名空间 `ns:name`。同时兼容 Copilot 的 `*.prompt.md` 与 Gemini 的 `*.toml`。

---

## 由 OC 独立管理技能

在「设置 → 技能目录」开启「由 OC 独立管理技能」，点击「打开 OC 技能库」即可在文件管理器中添加、编辑或移除文件。所有 Agent 共用这份库，位于 OC 应用数据目录下的 `skill-library/`。

- 将技能连同脚本和资源复制到 `skills/<名称>/`，入口文件为 `SKILL.md`。
- 将提示词命令放入 `commands/<名称>.md`。同名时优先使用技能。
- 保存后从下一轮对话生效。文件变动后可在 `/` 菜单点击刷新。

开启后，OC 的菜单和命令展开仅使用这份库。空库也不会回退到其他目录。关闭开关即可恢复原来的扫描范围和自定义目录。切换不会复制、移动或删除已有技能。

每轮对话中，OC 会把独立库的技能名称、描述和路径提供给 Agent。Claude Code 通过 `--disable-slash-commands` 停用原生命令，Codex 通过 `skills/list` 获取原生技能路径并在当前会话配置中禁用它们，需要对应版本的 CLI 支持。Antigravity 通过提示词限定技能范围，仍可能自行加载本机技能。此设置不限制文件系统访问，也不会清除历史对话中的技能内容。

## 默认模式的扫描路径与优先级

Orion Code 自动扫描主流 AI 编程生态的技能与命令目录。若存在同名项，严格按以下自上而下的层级顺序取第一个：

| 优先级层级 | 扫描路径 |
|---|---|
| **1. 项目级**（会话目录、工作区内各仓库及其上级目录，向上追溯至用户主目录为止） | `.claude/skills` · `.claude/commands` · `.agents/skills` · `.codex/skills` · `.codex/prompts` · `.github/skills` · `.github/prompts` · `.cursor/skills` · `.cursor/commands` · `.opencode/skill(s)` · `.opencode/command` · `.gemini/skills` · `.gemini/commands` |
| **2. 用户级** | `~/.claude/skills` · `~/.claude/commands`（遵循 `CLAUDE_CONFIG_DIR`）· `~/.agents/skills` · `$CODEX_HOME/skills` · `$CODEX_HOME/prompts` · `/etc/codex/skills` · `~/.copilot/skills` · `~/.cursor/skills` · `~/.cursor/commands` · `~/.config/opencode/skill(s)` · `~/.config/opencode/command` · `~/.gemini/skills` · `~/.gemini/commands` · `~/.gemini/config/skills` · `~/.gemini/antigravity/skills` |
| **3. 自定义** | 「设置 → 技能目录」中手动添加的目录（若目录本身直接包含 `SKILL.md`，则视为单个技能） |
| **4. 插件级** | **Claude**：`~/.claude/plugins/installed_plugins.json` 记录的安装目录下的 `skills/` 与 `commands/`<br>**Antigravity**：`~/.gemini/config/plugins/<插件>/skills/`（以 `插件:名称` 命名） |

---

## 跨 Agent 展开规则

以 `/名称 参数` 开头的消息会在发送阶段由 Orion Code 统一展开，**不依赖底层 CLI 是否原生识别对应目录**，因此 **Claude Code、Codex 与 Antigravity 可互通使用任意位置的技能与命令**：

- **技能（`SKILL.md`）**：展开为「读取该 `SKILL.md` 并按其指引执行」的指令。当技能目录位于当前工作目录之外时，Claude Code 与 Antigravity 会自动附加 `--add-dir` 授予读取权限。
- **提示词命令**：展开为文件正文，并自动替换参数占位符：
  - `$ARGUMENTS` / `{{args}}`：替换为完整参数字符串
  - `$1` … `$9`：按位置替换为对应参数
  - 若正文中不含占位符，则自动将参数附在正文末尾
- **记录展示**：会话历史记录中依然保留你输入的原始 `/名称 参数` 文本，保持对话简洁可读。
