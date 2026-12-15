import type { AgentKind } from "../lib/types";
import { useModelList } from "../lib/useModelList";
import { promptDialog } from "./Dialogs";
import { Picker, type PickerOption } from "./Picker";

/** Shown until (or if) the live model list can't be read. */
const FALLBACK_MODELS: Record<AgentKind, PickerOption[]> = {
  claude: [
    { value: "opus", label: "Opus", desc: "最强，适合复杂任务" },
    { value: "sonnet", label: "Sonnet", desc: "均衡，日常编码" },
    { value: "haiku", label: "Haiku", desc: "最快，简单任务" },
  ],
  codex: [],
  antigravity: [],
};

/** Value used in the picker for "no --model flag, use the CLI's own default". */
const DEFAULT_VALUE = "";

interface Props {
  agent: AgentKind;
  model?: string | null;
  activeModel?: string | null;
  cliDefault?: string | null;
  disabled: boolean;
  onSelect: (model: string) => void;
}

export function ModelPicker({ agent, model, activeModel, cliDefault, disabled, onSelect }: Props) {
  const { list: modelList, loading: modelsLoading, refresh: refreshModels } = useModelList(agent);
  const live: PickerOption[] = (modelList?.models ?? []).map((m) => ({ value: m.id, label: m.label, desc: m.desc && m.desc !== m.id ? m.desc : m.label !== m.id ? m.id : undefined }));
  const presets = live.length ? live : FALLBACK_MODELS[agent];
  const selected = model ?? DEFAULT_VALUE;
  const modelOptions: PickerOption[] = [
    { value: DEFAULT_VALUE, label: "默认", desc: cliDefault ? `跟随 CLI 配置 · ${cliDefault}` : "跟随 CLI 配置" },
    ...presets,
  ];
  if (selected && !presets.some((o) => o.value === selected)) modelOptions.push({ value: selected, label: selected, desc: "自定义" });
  const presetLabel = presets.find((o) => o.value === selected)?.label ?? selected;
  const modelLabel = activeModel || (selected ? presetLabel : cliDefault) || "默认";
  const modelNote = modelsLoading ? (
    "正在获取模型列表…"
  ) : modelList?.error ? (
    <span className="warn" title={modelList.error}>
      {live.length ? `部分来源不可用 · ${modelList.source}` : "未能获取模型列表"}：{modelList.error.length > 120 ? modelList.error.slice(0, 120) + "…" : modelList.error}
    </span>
  ) : modelList?.source ? (
    `来源：${modelList.source}`
  ) : null;

  return (
    <Picker
      icon="spark"
      label={modelLabel}
      title={activeModel ? `当前模型：${activeModel}` : "选择模型"}
      heading="模型"
      options={modelOptions}
      value={selected}
      disabled={disabled}
      note={modelNote}
      searchable={10}
      onSelect={onSelect}
      footer={[
        { label: modelsLoading ? "正在刷新…" : "刷新模型列表", onClick: refreshModels },
        {
          label: "自定义模型…",
          onClick: async () => {
            const m = await promptDialog({ title: "自定义模型", label: "输入 CLI 支持的模型名称或别名", initial: model ?? "" });
            if (m && m.trim()) onSelect(m.trim());
          },
        },
      ]}
    />
  );
}
