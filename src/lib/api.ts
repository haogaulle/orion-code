import { Channel, invoke } from "@tauri-apps/api/core";
import type * as T from "./types";

export const api = {
  snapshot: () => invoke<T.Snapshot>("app_snapshot"),
  settingsUpdate: (settings: T.Settings) => invoke<T.Settings>("settings_update", { settings }),
  windowSetTheme: (theme: T.ThemePref) => invoke<void>("window_set_theme", { theme }),
  agentsCheck: () => invoke<T.AgentStatus[]>("agents_check"),
  agentModels: (agent: T.AgentKind, refresh = false) => invoke<T.ModelList>("agent_models", { agent, refresh }),
  agentDefaultModel: (agent: T.AgentKind) => invoke<string | null>("agent_default_model", { agent }),
  /** Reasoning levels `model` offers ("" = the CLI's default model). */
  agentEfforts: (agent: T.AgentKind, model: string, refresh = false) => invoke<T.EffortList>("agent_efforts", { agent, model, refresh }),

  repoAddLocal: (path: string, init = false) => invoke<T.Repo>("repo_add_local", { path, init }),
  repoClone: (taskId: string, url: string, parent?: string, name?: string) =>
    invoke<T.Repo>("repo_clone", { taskId, url, parent: parent || null, name: name || null }),
  repoRemove: (id: string) => invoke<void>("repo_remove", { id }),
  repoOverview: (path: string) => invoke<T.RepoOverview>("repo_overview", { path }),
  repoSetRunConfigs: (id: string, configs: T.RunConfig[]) => invoke<T.Repo>("repo_set_run_configs", { id, configs }),
  /** Ask an agent (read-only) which commands start the project in `path`. */
  runConfigGenerate: (taskId: string, path: string, agent?: T.AgentKind) =>
    invoke<T.RunConfig[]>("run_config_generate", { taskId, path, agent: agent ?? null }),
  runConfigCancel: (taskId: string) => invoke<boolean>("run_config_cancel", { taskId }),

  workspaceCreate: (input: { name: string; items: T.ItemSpec[] }) =>
    invoke<T.Workspace>("workspace_create", { input }),
  workspaceAddItem: (id: string, item: T.ItemSpec) => invoke<T.Workspace>("workspace_add_item", { id, item }),
  /** Take a member out of a workspace; `deleteWorktree` also deletes a worktree created for it. */
  workspaceRemoveItem: (id: string, path: string, deleteWorktree: boolean, deleteBranch: boolean) =>
    invoke<T.Workspace>("workspace_remove_item", { id, path, deleteWorktree, deleteBranch }),
  /** `deleteWorktrees`: also delete the worktrees (and branches) created for it. */
  workspaceDelete: (id: string, deleteWorktrees: boolean) => invoke<void>("workspace_delete", { id, deleteWorktrees }),
  workspaceRename: (id: string, name: string) => invoke<T.Workspace>("workspace_rename", { id, name }),

  /** `path`: any worktree of the repository. */
  worktreeList: (path: string) => invoke<T.WorktreeEntry[]>("worktree_list", { path }),
  worktreeAdd: (path: string, input: { path: string; branch: string; createBranch: boolean; base?: string | null; workDirs?: string[] }) =>
    invoke<string>("worktree_add", { path, input }),
  worktreeAction: (path: string, action: T.WorktreeAction) =>
    invoke<{ message: string; path?: string | null }>("worktree_action", { path, action }),

  openPath: (path: string, target: string, workspaceId?: string, worktreePath?: string) =>
    invoke<void>("open_path", { path, target, workspaceId: workspaceId ?? null, worktreePath: worktreePath ?? null }),
  /** Open an http(s) / mailto link in the system's default handler. */
  openUrl: (url: string) => invoke<void>("open_url", { url }),

  gitBranches: (path: string) => invoke<T.BranchList>("git_branches", { path }),
  gitLog: (
    path: string,
    limit: number,
    revs?: string[] | null,
    search?: string | null,
    includeRemotes = true,
    activeDays?: number | null,
    sinceDays?: number | null,
  ) =>
    invoke<T.LogResult>("git_log", {
      path,
      limit,
      revs: revs ?? null,
      search: search ?? null,
      includeRemotes,
      activeDays: activeDays ?? null,
      sinceDays: sinceDays ?? null,
    }),
  gitCommitDetail: (path: string, hash: string) => invoke<T.CommitDetail>("git_commit_detail", { path, hash }),
  gitCommitFileDiff: (path: string, hash: string, file: string) =>
    invoke<string>("git_commit_file_diff", { path, hash, file }),
  gitStatus: (path: string) => invoke<T.ChangedFile[]>("git_status", { path }),
  gitFileDiff: (path: string, file: string) => invoke<string>("git_file_diff", { path, file }),
  gitAction: (path: string, action: T.GitAction) => invoke<string>("git_action", { path, action }),
  gitOpState: (path: string) => invoke<T.RepoOp | null>("git_op_state", { path }),
  scopeChanges: (scope: T.Scope, sessionId?: string) => invoke<T.RepoChanges[]>("scope_changes", { scope, sessionId: sessionId ?? null }),

  sessionCreate: (input: { scope: T.Scope; agent: T.AgentKind; title?: string; model?: string; access?: T.Access }) =>
    invoke<T.SessionMeta>("session_create", { input }),
  sessionDetail: (id: string) => invoke<{ meta: T.SessionMeta; items: T.ChatItem[] }>("session_detail", { id }),
  sessionSearch: (scope: T.Scope, query: string) => invoke<T.SessionSearchHit[]>("session_search", { scope, query }),
  sessionSend: (id: string, text: string, attachments: T.Attachment[] = []) => invoke<void>("session_send", { id, text, attachments }),
  attachmentSave: (sessionId: string, name: string, mime: string, data: string) =>
    invoke<T.Attachment>("attachment_save", { sessionId, name, mime, data }),
  attachmentInfo: (paths: string[]) => invoke<T.Attachment[]>("attachment_info", { paths }),
  attachmentPreview: (path: string) => invoke<string>("attachment_preview", { path }),
  openSkillLibrary: () => invoke<void>("open_skill_library"),
  skillList: (sessionId: string) => invoke<T.Skill[]>("skill_list", { sessionId }),
  sessionStop: (id: string) => invoke<boolean>("session_stop", { id }),
  sessionAnswer: (id: string, requestId: string, answers: Record<string, string[]>) => invoke<void>("session_answer", { id, requestId, answers }),
  sessionDelete: (id: string) => invoke<void>("session_delete", { id }),
  sessionMarkRead: (id: string) => invoke<T.SessionMeta>("session_mark_read", { id }),
  sessionPatch: (id: string, patch: { title?: string; model?: string; effort?: string; fast?: boolean; access?: T.Access }) =>
    invoke<T.SessionMeta>("session_patch", {
      id,
      title: patch.title ?? null,
      model: patch.model ?? null,
      effort: patch.effort ?? null,
      fast: patch.fast ?? null,
      access: patch.access ?? null,
    }),
  sessionAddExtraScopes: (id: string, scopes: T.Scope[]) => invoke<T.SessionMeta>("session_add_extra_scopes", { id, scopes }),
  /** `files`: describe only these paths; all changes when omitted. */
  commitMessageGenerate: (taskId: string, path: string, agent?: T.AgentKind, model?: string, files?: string[]) =>
    invoke<string>("commit_message_generate", { taskId, path, agent: agent ?? null, model: model ?? null, files: files ?? null }),
  commitMessageCancel: (taskId: string) => invoke<boolean>("commit_message_cancel", { taskId }),
  commitMessageDefaultPrompt: () => invoke<string>("commit_message_default_prompt"),
  sessionClearFiles: (id: string) => invoke<T.SessionMeta>("session_clear_files", { id }),

  /** `run`: a command to run instead of an interactive shell (the terminal ends with it). */
  termOpen: (id: string, cwd: string, run: string | null, cols: number, rows: number, onEvent: Channel<T.TermEvent>) =>
    invoke<void>("term_open", { id, cwd, run, cols, rows, onEvent }),
  /** Ctrl+C, then kill the process tree if it keeps running; resolves once it has exited. */
  termStop: (id: string) => invoke<boolean>("term_stop", { id }),
  termWrite: (id: string, data: string) => invoke<void>("term_write", { id, data }),
  termResize: (id: string, cols: number, rows: number) => invoke<void>("term_resize", { id, cols, rows }),
  termClose: (id: string) => invoke<void>("term_close", { id }),

  /**
   * File browsing/editing; `rel` paths are relative to `root`: a repository / worktree folder, or
   * `wsRoot(id)` for a workspace, whose top-level folders are its members (see lib/files).
   */
  fsListDir: (root: string, rel: string) => invoke<T.FsEntry[]>("fs_list_dir", { root, rel }),
  fsRead: (root: string, rel: string) => invoke<T.FileContent>("fs_read_file", { root, rel }),
  /** Fails with a message starting "CONFLICT" when the file changed since `expectedMtime` (unless `force`). */
  fsWrite: (root: string, rel: string, text: string, encoding: string, expectedMtime: number | null, force = false) =>
    invoke<number>("fs_write_file", { root, rel, text, encoding, expectedMtime, force }),
  fsStat: (root: string, rels: string[]) => invoke<(number | null)[]>("fs_stat", { root, rels }),
  fsCreate: (root: string, rel: string, dir: boolean) => invoke<string>("fs_create", { root, rel, dir }),
  fsRename: (root: string, from: string, to: string) => invoke<string>("fs_rename", { root, from, to }),
  fsDelete: (root: string, rel: string) => invoke<void>("fs_delete", { root, rel }),
  fsIndex: (root: string) => invoke<string[]>("fs_index", { root }),
};
