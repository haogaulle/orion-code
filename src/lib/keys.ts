/** Platform checks shared by every keyboard shortcut in the app. */
export const isMac = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
export const isWindows = /Win/.test(navigator.platform || navigator.userAgent);

/** Shows / hides the right side panel of the AI session view (⌘⌥B on macOS), next to Ctrl+B for the left sidebar. */
export const SIDE_TOGGLE_HINT = isMac ? "⌘⌥B" : "Ctrl+Alt+B";

export function isSideToggleKey(e: KeyboardEvent): boolean {
  const mod = isMac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
  return mod && e.altKey && !e.shiftKey && e.code === "KeyB" && !e.repeat;
}

/** One shortcut: the keys on Windows / Linux, the keys on macOS (each a list of alternatives), and what it does. */
export type Shortcut = [win: string[], mac: string[], desc: string];

export interface ShortcutGroup {
  id: string;
  title: string;
  items: Shortcut[];
}

/**
 * Every keyboard shortcut of Orion Code, shown in Settings. Keep it in step with
 * the key handlers (and with the tables in README.md) when a shortcut changes.
 */
export const SHORTCUT_GROUPS: ShortcutGroup[] = [
  {
    id: "app",
    title: "界面",
    items: [
      [["Ctrl+B"], ["⌘B"], "展开 / 收起左侧栏"],
      [["Ctrl+Alt+B"], ["⌘⌥B"], "展开 / 收起 Nova 的跟进任务或 AI 会话右侧边栏（「标签页」布局下为改动面板）"],
      [["Ctrl+Shift+M"], ["⌘⇧M"], "最大化 / 还原右侧边栏（「会话优先」布局）"],
      [["Ctrl+`"], ["⌃`"], "显示终端 / 返回之前的面板或标签页"],
      [["Esc"], ["Esc"], "关闭弹窗、菜单和下拉列表"],
    ],
  },
  {
    id: "chat",
    title: "AI 会话",
    items: [
      [["Enter"], ["↩"], "发送消息"],
      [["Shift+Enter"], ["⇧↩"], "换行"],
      [["/"], ["/"], "在输入框开头调出技能与提示词命令"],
      [["↑ / ↓"], ["↑ / ↓"], "在技能列表中选择"],
      [["Enter", "Tab"], ["↩", "Tab"], "补全选中的技能"],
      [["Esc"], ["Esc"], "关闭技能列表"],
      [["Ctrl+V"], ["⌘V"], "粘贴剪贴板中的图片作为附件"],
      [["Ctrl+单击"], ["⌘单击"], "多选会话"],
      [["Shift+单击"], ["⇧单击"], "连续选择会话"],
      [["Esc"], ["Esc"], "退出会话多选"],
    ],
  },
  {
    id: "editor",
    title: "文件编辑",
    items: [
      [["Ctrl+P"], ["⌘P"], "按文件名模糊搜索并打开（↑ / ↓ 选择，Enter 打开）"],
      [["Ctrl+S"], ["⌘S"], "保存当前文件"],
      [["Ctrl+Shift+S"], ["⌘⇧S"], "保存全部"],
      [["Ctrl+W"], ["⌘W"], "关闭当前文件标签（有未保存修改时询问）"],
      [["Ctrl+Tab", "Ctrl+PageDown / PageUp"], ["⌃Tab", "⌃PageDown / PageUp"], "切换文件标签（加 Shift 反向）"],
      [["Ctrl+F"], ["⌘F"], "查找与替换"],
      [["F3 / Shift+F3"], ["⌘G / ⌘⇧G"], "下一个 / 上一个匹配"],
      [["Ctrl+D"], ["⌘D"], "选中下一个相同内容（多光标）"],
      [["Ctrl+/"], ["⌘/"], "切换行注释"],
      [["Ctrl+Alt+G"], ["⌘⌥G"], "跳转到行"],
      [["Alt+Z"], ["⌥Z"], "切换自动换行"],
    ],
  },
  {
    id: "tree",
    title: "文件树（获得焦点时）",
    items: [
      [["↑ / ↓"], ["↑ / ↓"], "移动选中项"],
      [["← / →"], ["← / →"], "折叠 / 展开文件夹，或回到上级"],
      [["Enter"], ["↩"], "打开文件、展开文件夹"],
      [["F2"], ["F2"], "重命名"],
      [["Delete"], ["Delete"], "删除"],
    ],
  },
  {
    id: "terminal",
    title: "终端",
    items: [
      [["Alt+Shift+=", "Ctrl+Shift+D"], ["⌘D", "⌥⇧="], "向右拆分"],
      [["Alt+Shift+-", "Ctrl+Shift+E"], ["⌘⇧D", "⌥⇧-"], "向下拆分"],
      [["Alt+方向键"], ["⌘⌥方向键"], "切换到相邻窗格"],
      [["Alt+Shift+方向键"], ["⌥⇧方向键"], "调整窗格大小"],
      [["Ctrl+Shift+Enter"], ["⌘⇧↩"], "最大化 / 还原当前窗格"],
      [["Ctrl+Shift+W"], ["⌘W"], "关闭当前窗格"],
      [["Ctrl+Shift+T"], ["⌘T"], "在当前目录新建终端标签"],
      [["Ctrl+Tab / Ctrl+Shift+Tab", "Ctrl+PageDown / PageUp"], ["⌃Tab / ⌃⇧Tab"], "切换终端标签"],
      [
        ["Ctrl+Shift+C / Ctrl+Shift+V"],
        ["⌘C / ⌘V"],
        isWindows ? "复制 / 粘贴（有选区时 Ctrl+C 复制，Ctrl+V 粘贴）" : "复制 / 粘贴",
      ],
      [["Ctrl+`"], ["⌃`"], "显示终端 / 返回之前的面板或标签页"],
    ],
  },
  {
    id: "git",
    title: "Git",
    items: [
      [["Ctrl+Enter"], ["⌘↩"], "提交对话框中提交"],
      [["Enter"], ["↩"], "提交历史中搜索提交信息"],
    ],
  },
];

/** The keys of a shortcut on this platform. */
export const keysOf = ([win, mac]: Shortcut): string[] => (isMac ? mac : win);
