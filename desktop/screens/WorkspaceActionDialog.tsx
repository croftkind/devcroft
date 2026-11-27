import { Scroll, Text, View, signal, windowSize } from "nsh";
import { Button, Dialog, Input, MenuButton } from "nsh/base";
import { toolbarButtonClass } from "./WorkspaceActivity";
import { modelIds, models, selectModel, type ModelSelection } from "./workspaceModels";
import type { InspectorItem, PreviewWorkspace } from "./workspacePreview";
import { Icon, IconButton, workspaceSurfaceClass } from "./workspaceUI";

export type WorkspaceAction = "task" | "chat" | "review" | "child";
export type WorkspaceActionValues = { title: string; prompt: string; modelSelection: ModelSelection };

const titles: Record<WorkspaceAction, string> = { task: "New Task", chat: "New Workspace Chat", review: "Start Independent Review", child: "New Child Thread" };
const actions: Record<WorkspaceAction, string> = { task: "Create Task", chat: "Start Chat", review: "Start Review", child: "Create Child Thread" };
const labelClass = "text-[12px] font-semibold text-[#c6c6cf]";
const fieldClass = "min-w-0 rounded-lg border border-[#383840] bg-[#101014] px-3 text-[13px] text-[#ededf1] placeholder:text-[#81818e] focus:border-[#849bf1]";

export function WorkspaceActionDialog(props: {
  action: WorkspaceAction;
  workspace: PreviewWorkspace;
  repositories: InspectorItem[];
  initialModel: ModelSelection["model"];
  onClose: () => void;
  onSubmit: (values: WorkspaceActionValues) => void;
}) {
  const title = signal("");
  const prompt = signal("");
  const selection = signal(selectModel(props.initialModel, props.action === "chat" ? "Medium" : "High"));
  const model = () => models[selection().model];
  const chooseModel = (id: string) => {
    const next = modelIds.find((modelId) => modelId === id);
    if (next) selection.set(selectModel(next, selection().effort));
  };
  const chooseEffort = (id: string) => {
    const effort = model().efforts.find((option) => option === id);
    if (effort) selection.set({ ...selection(), effort });
  };
  const named = props.action === "task" || props.action === "child";
  const titleLabel = props.action === "child" ? "Thread Name" : "Task Name";
  const valid = () => !named || title().trim().length > 0;
  const submit = () => {
    if (valid()) props.onSubmit({ title: title().trim(), prompt: prompt().trim(), modelSelection: selection() });
  };
  const review = props.action === "review";

  return (
    <Dialog accessibilityLabel={titles[props.action]} animation="fade" backdropClass="bg-[#000000a0]" class="absolute inset-0 items-center justify-center"
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}>
      <View class={`${workspaceSurfaceClass} overflow-hidden rounded-2xl shadow-xl`} style={{ width: Math.min(500, windowSize().width - 24), maxHeight: windowSize().height - 24 }}>
        <View class="h-[52px] shrink-0 flex-row items-center gap-2 border-b border-[#323239] px-4">
          <Icon name={review ? "shield" : props.action === "chat" ? "bubble" : "plus"} color="#a78bfa" size={16} />
          <Text class="flex-1 text-[15px] font-semibold text-[#eeeef2]">{titles[props.action]}</Text>
          <IconButton label="Close dialog" icon="close" size={13} onPress={props.onClose} />
        </View>
        <Scroll class="min-h-0 shrink" contentClass="gap-4 p-4">
          {named && (
            <View class="gap-1.5">
              <Text class={labelClass}>{titleLabel}</Text>
              <Input accessibilityLabel={titleLabel} autoFocus class={`${fieldClass} h-9`} placeholder={props.action === "child" ? "Name this thread…" : "Name this task…"} value={title()} onChange={({ value }) => title.set(value)} />
            </View>
          )}
          <View class="gap-1.5">
            <Text class={labelClass}>{review ? "Review Focus" : "Initial Prompt"}</Text>
            <Input accessibilityLabel={review ? "Review Focus" : "Initial Prompt"} autoFocus={!named} class={`${fieldClass} h-[72px] py-2`} multiline
              placeholder={review ? "What should the reviewer focus on?" : "What would you like to work on?"}
              value={prompt()} onChange={({ value }) => prompt.set(value)} />
          </View>
          {(props.action === "task" || review) && (
            <View class="gap-1.5">
              <Text class={labelClass}>{review ? "Snapshot revisions" : "Isolated worktrees"}</Text>
              <View class="gap-1.5 rounded-lg border border-[#303037] bg-[#111115] p-2.5">
                {props.repositories.length > 0 ? props.repositories.map((repo) => (
                  <View class="flex-row items-center gap-2">
                    <Icon name="branch" size={12} color="#6dc39e" />
                    <Text class="flex-1 text-[12px] text-[#dadbe2]">{repo.title}</Text>
                    <Text class="font-mono text-[10px] text-[#a1a1ac]">{review ? "a1b2c3d" : "main"}</Text>
                  </View>
                )) : <Text class="text-xs text-[#a1a1ac]">{props.workspace.repositoryCount} repositories in {props.workspace.name}</Text>}
              </View>
            </View>
          )}
          <View class="flex-row gap-3">
            <View class="flex-1 gap-1.5">
              <Text class={labelClass}>Agent model</Text>
              <MenuButton accessibilityLabel="Agent model" class={toolbarButtonClass} items={modelIds.map((id) => ({ id, label: models[id].label, checked: id === selection().model }))} onSelect={({ id }) => chooseModel(id)}>
                <Text class="flex-1 text-[11px] text-[#dddde5]">{model().label}</Text><Icon name="chevron" size={11} />
              </MenuButton>
            </View>
            <View class="w-[130px] gap-1.5">
              <Text class={labelClass}>Reasoning effort</Text>
              <MenuButton accessibilityLabel="Reasoning effort" class={toolbarButtonClass} disabled={model().efforts.length === 1} items={model().efforts.map((id) => ({ id, label: id, checked: id === selection().effort }))} onSelect={({ id }) => chooseEffort(id)}>
                <Text class="flex-1 text-[11px] text-[#dddde5]">{selection().effort}</Text>{model().efforts.length > 1 && <Icon name="chevron" size={11} />}
              </MenuButton>
            </View>
          </View>
        </Scroll>
        <View class="shrink-0 flex-row justify-end gap-2 border-t border-[#323239] p-3">
          <Button class={`${toolbarButtonClass} h-8 px-3`} onPress={props.onClose}><Text class="text-xs text-[#dddde5]">Cancel</Text></Button>
          <Button class="h-8 items-center justify-center rounded-lg bg-[#e9e6ef] px-3 hover:bg-white disabled:opacity-50" disabled={!valid()} onPress={submit}>
            <Text class="text-xs font-semibold text-[#1b1722]">{actions[props.action]}</Text>
          </Button>
        </View>
      </View>
    </Dialog>
  );
}
