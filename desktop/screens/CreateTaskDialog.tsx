import { View, cleanup, keymap, signal, token } from "nsh";
import { Button, Dialog, DialogSurface, Icon, IconButton } from "../ui";
import { Input, Text } from "./fontScale";
import { registerShortcutScope } from "./navigation/navigationStore";
import { TaskDescriptionEditor } from "./TaskDescription";

export function CreateTaskDialog(props: {
  workspaceId: string;
  subtask?: boolean;
  context?: string;
  busy: boolean;
  error: string;
  onCancel: () => void;
  onCreate: (title: string, description: string) => void;
}) {
  const pending = signal(false);
  const title = signal("");
  const description = signal("");
  const action = props.subtask ? "Create subtask" : "Create task";
  const shortcut = keymap.label("mod+enter");
  const canSubmit = () => !props.busy && !pending() && !!title().trim();
  const submit = () => {
    if (canSubmit()) props.onCreate(title().trim(), description());
  };
  const cancel = () => { if (!props.busy) props.onCancel(); };
  cleanup(keymap.bind({ "mod+enter": submit }, { when: "always", overFocused: true }));
  cleanup(registerShortcutScope({
    id: "create-task-dialog",
    shortcuts: () => ({
      left: [{ key: shortcut, label: action }],
      right: [{ key: "esc", label: "Cancel" }],
    }),
  }));

  return (
    <Dialog accessibilityLabel={action + " dialog"} closeOnBackdropPress={false} closeOnEscape={!props.busy}
      onOpenChange={({ open }) => { if (!open) cancel(); }}>
      {/* Match the 668pt task text column plus 16pt padding, a 1pt border and 20pt editor inset on each side. */}
      <DialogSurface accessibilityLabel={action + " form"} class="w-[742px] max-w-[92%] max-h-[92%] gap-3 p-4">
        <View class="shrink-0 flex-row items-center gap-2">
          <Icon name="listView" size={16} color={token("dev-secondary")} />
          <Text role="header" class="shrink-0 text-(length:--text-heading) font-semibold text-foreground">
            {props.subtask ? "New subtask" : "New task"}
          </Text>
          <View class="min-w-0 flex-1 flex-row items-center gap-2">
            {props.context && <>
              <Icon name={props.subtask ? "chevronRight" : "link"} size={12} color={token("dev-caption")} />
              <Text class="min-w-0 shrink line-clamp-1 text-xs text-dev-muted">{props.context}</Text>
            </>}
          </View>
          <IconButton label="Close dialog" icon="close" size="xs" iconSize={12} disabled={props.busy} onPress={cancel} />
        </View>
        <View class="min-h-0 shrink overflow-hidden rounded-lg corner-squircle border border-dev-field-outline bg-dev-field focus-within:border-ring">
          <Input autoFocus accessibilityLabel={props.subtask ? "Subtask title" : "New task title"}
            placeholder={props.subtask ? "Subtask title" : "Task title"} readonly={props.busy}
            class="min-h-12 shrink-0 px-5 text-(length:--text-dialog) font-semibold text-foreground placeholder:text-dev-caption"
            onChange={({ value }) => title.set(value)} onSubmit={submit} />
          <View class="mx-5 h-px shrink-0 bg-dev-divider" />
          <TaskDescriptionEditor embedded workspaceId={props.workspaceId} label="New task description"
            autoFocus={false} markdown={description()} busy={props.busy} onChange={description.set} onPending={pending.set} />
        </View>
        {!!props.error && <Text role="alert" class="text-xs text-dev-error-label">{props.error}</Text>}
        <View class="shrink-0 flex-row items-center justify-end gap-2">
          <Button variant="ghost" accessibilityLabel={props.subtask ? "Cancel subtask" : "Cancel new task"}
            disabled={props.busy} onPress={cancel}>
            <Text class="text-xs font-medium text-dev-secondary">Cancel</Text>
          </Button>
          <Button variant="primary" accessibilityLabel={action} disabled={!canSubmit()} onPress={submit}>
            <Text class="text-xs font-semibold text-primary-foreground">{props.busy ? "Creating…" : action}</Text>
            <Text class="text-xs text-primary-foreground/70">{shortcut}</Text>
          </Button>
        </View>
      </DialogSurface>
    </Dialog>
  );
}
