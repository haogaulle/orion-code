/** `worktree`: a single linked worktree of an imported repository, keyed by its path. */
export type Scope = { kind: "repo"; id: string } | { kind: "workspace"; id: string } | { kind: "worktree"; id: string };

export interface Repo {
  id: string;
  name: string;
  path: string;
  originUrl?: string | null;
  addedAt: number;
  /** Commands that start the project; worktrees and workspaces of the repo use them too. */
  runConfigs: RunConfig[];
}

export interface RunConfig {
  id: string;
  name: string;
  /** Typed into a new terminal; several lines run one after another. */
  command: string;
  /** Folder relative to the repository root ("" for the root). */
  cwd: string;
}

/** A repository folder or worktree that belongs to a workspace; it stays where it is on disk. */
export interface WorkspaceItem {
  repoId: string;
  /** Unique in the workspace: the top-level folder it shows as in the workspace's file tree. */
  name: string;
  /** Where it really is. */
  path: string;
  branch: string;
  base?: string | null;
  createdBranch: boolean;
  /** The worktree was created for this workspace (so it may be deleted with it). */
  createdWorktree?: boolean;
  /** Working directories relative to `path` (inherited from the worktree; empty means root). */
  workDirs?: string[];
}

export interface Workspace {
  id: string;
  name: string;
  /** The workspace's own folder: AGENTS.md / CLAUDE.md / .code-workspace; where its AI sessions run. */
  path: string;
  createdAt: number;
  items: WorkspaceItem[];
}

export interface TouchedFile {
  path: string;
  kind: "edit" | "write" | "delete" | string;
  updatedAt: number;
}

export type AgentKind = "claude" | "codex" | "antigravity";
export type Access = "readonly" | "edit" | "full";

export interface SessionMeta {
  id: string;
  title: string;
  agent: AgentKind;
  scope: Scope;
  cwd: string;
  agentSessionId?: string | null;
  model?: string | null;
  /** Model the CLI reported running with on the last turn. */
  activeModel?: string | null;
  /** Reasoning effort passed to the CLI; older sessions get the Settings default on their next turn. */
  effort?: string | null;
  /** Fast mode passed to the CLI; older sessions get the Settings default on their next turn. */
  fast?: boolean | null;
  /** Fast mode as Claude Code reported it on the last turn ("cooldown": temporarily at normal speed). */
  fastState?: "on" | "off" | "cooldown" | null;
  access: Access;
  createdAt: number;
  updatedAt: number;
  status: "idle" | "running" | "error";
  files: TouchedFile[];
  turns: number;
  costUsd: number;
  inputTokens: number;
  outputTokens: number;
  /** A turn finished (done or failed) since the user last looked at this session. */
  unread?: boolean;
  /** The running turn waits for the user to answer a question the agent asked. */
  waiting?: boolean;
  /** Additional existing repos / worktrees / workspaces attached to this session (append-only). */
  extraScopes?: Scope[];
}

export interface SessionSearchHit {
  id: string;
  /** True when the session title itself matched all query terms. */
  titleMatch: boolean;
  /** Short excerpt around the best matching content in the transcript, if any. */
  snippet?: string | null;
}

export interface Opener {
  id: string;
  name: string;
  program: string;
  args: string[];
}

export interface Settings {
  cloneRoot: string;
  claudeBin: string;
  codexBin: string;
  antigravityBin: string;
  defaultAgent: AgentKind;
  defaultAccess: Access;
  /** Model new Claude Code sessions start with; "" uses the CLI default. */
  claudeModel: string;
  /** Reasoning effort new Claude Code sessions start with. */
  claudeEffort: string;
  /** Model new Codex sessions start with; "" uses the CLI default. */
  codexModel: string;
  /** Reasoning effort new Codex sessions start with. */
  codexEffort: string;
  /** Model new Antigravity sessions start with; "" uses the CLI default. */
  antigravityModel: string;
  /** Reasoning effort new Antigravity sessions start with. */
  antigravityEffort: string;
  /** Whether new Claude Code sessions start in fast mode. */
  claudeFast: boolean;
  /** Whether new Codex sessions start in fast mode. */
  codexFast: boolean;
  /** Whether new Antigravity sessions start in fast mode (used if CLI exposes a speed option). */
  antigravityFast: boolean;
  openers: Opener[];
  motion: MotionSettings;
  managedSkills: boolean;
  /** Extra folders scanned for skills / prompt commands. */
  skillDirs: string[];
  /** Agent for AI commit messages; "" follows `defaultAgent`. */
  commitAgent: "" | AgentKind;
  /** Model for AI commit messages; "" uses the CLI default. */
  commitModel: string;
  /** System prompt for AI commit messages; "" uses the built-in one. */
  commitPrompt: string;
  /** Shell for integrated terminals (program plus optional arguments); "" picks the platform default. */
  terminalShell: string;
  /** CSS font-family list for terminals (e.g. a Nerd Font); "" uses the built-in monospace stack. */
  terminalFontFamily: string;
  /** Terminal font size in px; 0 uses the default. */
  terminalFontSize: number;
  /** Layout of repo / worktree / workspace views: "chat" (default; AI sessions with a right side panel) or "tabs" (top tabs). */
  layout: "tabs" | "chat";
  /** Color theme preference: "system" (follow OS), "light", or "dark". */
  theme: ThemePref;
}

export type ThemePref = "system" | "light" | "dark";

export interface MotionSettings {
  /** Master switch for AI-session animations. */
  enabled: boolean;
  shimmer: boolean;
  finale: boolean;
}

export interface Snapshot {
  repos: Repo[];
  workspaces: Workspace[];
  sessions: SessionMeta[];
  settings: Settings;
  running: string[];
}

export interface ToolCall {
  name: string;
  title: string;
  input: any;
  output?: string;
  status: "running" | "ok" | "error" | "cancelled";
  files?: string[];
}

export interface TurnStats {
  ok: boolean;
  durationMs?: number;
  costUsd?: number;
  inputTokens: number;
  outputTokens: number;
}

export interface ChatItem {
  id: string;
  kind: "user" | "assistant" | "reasoning" | "tool" | "notice" | "turn" | "question";
  ts: number;
  text?: string;
  tool?: ToolCall;
  level?: "info" | "warn" | "error";
  stats?: TurnStats;
  attachments?: Attachment[];
  question?: AgentQuestion;
}

/** Questions the agent asked mid-turn (Claude Code AskUserQuestion, Codex request_user_input). */
export interface AgentQuestion {
  requestId: string;
  questions: Ask[];
  status: "pending" | "answered" | "cancelled";
  /** Answers by question id. */
  answers?: Record<string, string[]>;
  /** Asked without stopping the turn (Codex request_user_input_async): answered with a message. */
  async?: boolean;
}

export interface Ask {
  id: string;
  header: string;
  question: string;
  options: { label: string; description: string }[];
  multiSelect: boolean;
  /** A typed answer is allowed besides the options. */
  other: boolean;
  /** The typed answer is secret: mask it. */
  secret: boolean;
  /** Whether this question can be left blank. */
  optional?: boolean;
}

export interface Attachment {
  path: string;
  name: string;
  mime: string;
  size: number;
}

export interface Skill {
  /** Typed after `/`. */
  name: string;
  description: string;
  path: string;
  dir: string;
  kind: "skill" | "command";
  scope: "project" | "user" | "plugin" | "custom" | "managed";
  /** Where it was found, e.g. ".claude/skills". */
  source: string;
}

export interface WorktreeInfo {
  path: string;
  branch?: string | null;
  head?: string | null;
  isMain: boolean;
  bare: boolean;
  detached: boolean;
  locked: boolean;
  lockReason?: string | null;
  prunable: boolean;
  prunableReason?: string | null;
}

export interface WorktreeEntry extends WorktreeInfo {
  shortHead?: string | null;
  exists: boolean;
  /** The directory the repo itself was imported from. */
  isRepoRoot: boolean;
  /** Workspaces this worktree is a member of. */
  workspaces: { id: string; name: string }[];
  repoId?: string | null;
  /** Custom working directories relative to this worktree root (empty = root). First entry is primary (AI cwd). */
  workDirs: string[];
  /** Configured working directories that currently do not exist on disk. */
  missingWorkDirs: string[];
  /** Whether every configured working directory currently exists on disk. */
  workDirExists: boolean;
}

export type WorktreeAction =
  | { op: "remove"; path: string; force: boolean; deleteBranch: boolean }
  | { op: "lock"; path: string; reason?: string | null }
  | { op: "unlock"; path: string }
  | { op: "move"; path: string; newPath: string }
  | { op: "prune" }
  | { op: "repair" }
  | { op: "addToWorkspace"; path: string; workspaceId: string }
  | { op: "setWorkDirs"; path: string; workDirs: string[] };

export interface RepoOverview {
  path: string;
  exists: boolean;
  branch?: string | null;
  head?: string | null;
  upstream?: string | null;
  ahead: number;
  behind: number;
  changes: number;
  state?: string | null;
  lastSubject?: string | null;
  lastTime?: number | null;
  remotes: string[];
  worktrees: WorktreeInfo[];
}

export interface BranchInfo {
  name: string;
  fullRef: string;
  kind: "local" | "remote" | "tag";
  remote?: string | null;
  head: string;
  upstream?: string | null;
  ahead: number;
  behind: number;
  gone: boolean;
  isCurrent: boolean;
  worktree?: string | null;
  date: number;
  subject: string;
}

export interface BranchList {
  current?: string | null;
  head?: string | null;
  branches: BranchInfo[];
  remotes: string[];
}

export interface Seg {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  c: number;
}

export interface RefLabel {
  name: string;
  kind: "head" | "local" | "remote" | "tag";
}

export interface Commit {
  hash: string;
  short: string;
  parents: string[];
  author: string;
  email: string;
  time: number;
  refs: RefLabel[];
  subject: string;
  graph: { col: number; color: number; segs: Seg[] };
}

export interface LogResult {
  commits: Commit[];
  lanes: number;
  hasMore: boolean;
  hasOlder: boolean;
  head?: string | null;
}

export interface CommitFile {
  path: string;
  oldPath?: string | null;
  status: string;
  additions?: number | null;
  deletions?: number | null;
}

export interface CommitDetail {
  hash: string;
  parents: string[];
  author: string;
  email: string;
  authorTime: number;
  committer: string;
  commitTime: number;
  message: string;
  files: CommitFile[];
}

export interface ChangedFile {
  path: string;
  abs: string;
  status: "added" | "modified" | "deleted" | "renamed" | "untracked" | "conflicted";
  staged: boolean;
  additions: number;
  deletions: number;
  oldPath?: string;
  /** Conflicted only: git's code, e.g. "UU" (both modified), "UD" (deleted by them). */
  conflict?: string;
  /** Conflicted only: conflict markers are still in the file. */
  markers?: boolean;
}

/** A merge / rebase / cherry-pick / revert stopped half-way. */
export interface RepoOp {
  kind: "merging" | "rebasing" | "cherry-picking" | "reverting";
  commit?: string | null;
  subject?: string | null;
  step?: number | null;
  total?: number | null;
  headName?: string | null;
  onto?: string | null;
  message: string;
  messageEditable: boolean;
  conflicts: number;
}

export interface RepoChanges {
  name: string;
  path: string;
  branch?: string | null;
  files: ChangedFile[];
  error?: string | null;
  op?: RepoOp | null;
  /** True when this working tree comes from a session's attached `extraScopes`. */
  extra?: boolean;
}

export interface AgentStatus {
  agent: AgentKind;
  path?: string | null;
  version?: string | null;
}

export interface ModelOption {
  id: string;
  label: string;
  desc?: string | null;
}

export interface EffortOption {
  id: string;
  desc?: string | null;
}

/** Reasoning levels a model offers, as the CLI reports them. */
export interface EffortList {
  /** Empty when the model has no effort setting. */
  levels: EffortOption[];
  /** The model the levels belong to (the CLI default resolved), if known. */
  model?: string | null;
  /** Whether the model offers fast mode, when the CLI says; unknown otherwise. */
  fast?: boolean | null;
  source: string;
  /** Why the official list could not be read; `levels` is then a built-in fallback. */
  error?: string | null;
}

/** The models an agent CLI's configured provider offers, as asked live. */
export interface ModelList {
  models: ModelOption[];
  /** Where the list came from (a URL, "ChatGPT 账户", a cache...). */
  source: string;
  /** Why the live list could not be read; `models` may then be a fallback. */
  error?: string | null;
}

export type GitAction =
  | { op: "checkout"; branch: string }
  | { op: "checkoutRemote"; remoteBranch: string; localName: string }
  | { op: "checkoutCommit"; hash: string }
  | { op: "createBranch"; name: string; start?: string | null; checkout: boolean }
  | { op: "renameBranch"; old: string; new: string }
  | { op: "deleteBranch"; name: string; force: boolean }
  | { op: "deleteRemoteBranch"; remote: string; name: string }
  | { op: "setUpstream"; branch: string; upstream: string }
  | { op: "merge"; branch: string; noFf: boolean }
  | { op: "rebase"; onto: string }
  | { op: "cherryPick"; hash: string }
  | { op: "revert"; hash: string }
  | { op: "reset"; hash: string; mode: "soft" | "mixed" | "hard" }
  | { op: "createTag"; name: string; hash: string; message?: string | null }
  | { op: "deleteTag"; name: string }
  | { op: "fetch"; prune: boolean }
  | { op: "pull"; rebase: boolean }
  | { op: "push"; branch?: string | null; setUpstream: boolean; force: boolean }
  | { op: "abortMerge" }
  | { op: "abortRebase" }
  | { op: "continueOp"; message?: string | null }
  | { op: "skipOp" }
  | { op: "abortOp" }
  | { op: "resolveConflict"; files: string[]; side: "mark" | "ours" | "theirs" }
  | { op: "stash"; message?: string | null }
  | { op: "stashPop" }
  | { op: "commitAll"; message: string }
  /** Only these paths (a rename's old path included); the rest stays as it is. */
  | { op: "commit"; message: string; files: string[] }
  | { op: "discard"; files: string[] };

export interface ItemSpec {
  repoId: string;
  branch: string;
  createBranch: boolean;
  base?: string | null;
  /** Use this existing worktree (or the repository folder) in place instead. */
  existing?: string | null;
  /** Where to create the new worktree; empty picks `<repo>.worktrees/<branch>` next to the repository. */
  path?: string | null;
  /** Optional working directories relative to the new worktree root. */
  workDirs?: string[];
}

export type TermEvent = { type: "data"; data: string } | { type: "exit"; code: number | null };

export interface FsEntry {
  name: string;
  dir: boolean;
  size: number;
  /** Matched by .gitignore. */
  ignored: boolean;
  symlink: boolean;
}

export interface FileContent {
  kind: "text" | "image" | "binary" | "large";
  text?: string | null;
  dataUrl?: string | null;
  encoding: string;
  size: number;
  mtime: number;
}
