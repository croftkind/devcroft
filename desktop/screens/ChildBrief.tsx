import { Scroll, View, signal, type Signal } from "nsh";
import { ThreadHost, type BriefSourceDto } from "devcroft/native";
import { Button } from "../ui";
import { Text } from "./fontScale";

export function ChildBrief(props: {
  workspaceId: string; sessionId: string; selected: Signal<BriefSourceDto[]>; disabled: boolean;
}) {
  const choices = signal<BriefSourceDto[]>([]);
  const open = signal(false);
  const busy = signal(false);
  const error = signal("");
  const toggle = async () => {
    if (open()) { open.set(false); return; }
    const { workspaceId, sessionId } = props;
    busy.set(true);
    error.set("");
    try {
      const sources = await ThreadHost.listBriefSources({ workspaceId, sessionId });
      if (workspaceId !== props.workspaceId || sessionId !== props.sessionId) return;
      choices.set(sources);
      open.set(true);
    } catch (e) {
      error.set(String(e));
    } finally { busy.set(false); }
  };
  return (
    <View class="min-w-0 gap-1">
      <Button accessibilityLabel="Choose parent context" disabled={props.disabled || busy()} onPress={() => void toggle()}>
        <Text class="text-xs text-dev-secondary">{open() ? "Done choosing context" : "Choose parent context"} · {props.selected().length}/4</Text>
      </Button>
      {error() && <Text role="alert" class="text-xs text-dev-error">{error()}</Text>}
      {(open() || props.selected().length > 0) && (
        <Scroll class="max-h-40" contentClass="gap-1">
          {props.selected().map((source) => (
            <Button embedded accessibilityLabel={`Remove ${source.sourceId}`} disabled={props.disabled}
              class="items-start rounded-md bg-dev-panel p-2 hover:bg-dev-hover"
              onPress={() => props.selected.update(items => items.filter(s => s.sourceId !== source.sourceId))}>
              <Text class="text-xs text-dev-foreground">{source.excerpt}</Text>
              <Text class="text-xs text-dev-link">Remove</Text>
            </Button>
          ))}
          {open() && choices().length === 0 && <Text class="text-xs text-dev-muted">No delivered messages to share.</Text>}
          {open() && choices().filter(source => !props.selected().some(s => s.sourceId === source.sourceId)).map(source => (
            <Button embedded accessibilityLabel={`Share ${source.sourceId}`} disabled={props.disabled || props.selected().length >= 4}
              class="items-start rounded-md p-2 hover:bg-dev-hover"
              onPress={() => props.selected.update(items => [...items, source])}>
              <Text class="line-clamp-2 text-xs text-dev-secondary">{source.excerpt}</Text>
            </Button>
          ))}
        </Scroll>
      )}
    </View>
  );
}
