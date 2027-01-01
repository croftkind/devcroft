import { token, ErrorBoundary, View, type JSX } from "nsh";
import { Text } from "../screens/fontScale";
import { Button } from "./Button";
import { Icon } from "./Icon";

export interface PaneErrorBoundaryProps {
  /** Human-readable name of the pane (e.g. "Conversation", "Pull Requests"). */
  name: string;
  children?: JSX.Element;
}

function errorMessage(error: unknown): string {
  if (error instanceof Error && error.message.trim()) return error.message.trim();
  const text = String(error ?? "").trim();
  return text && text !== "[object Object]" ? text : "An unexpected rendering error occurred.";
}

/**
 * Isolates rendering errors inside a major workspace pane so the rest of the
 * desktop shell stays responsive and the user can retry the failed pane.
 */
export function PaneErrorBoundary(props: PaneErrorBoundaryProps) {
  return (
    <ErrorBoundary
      fallback={(error, reset) => (
        <View
          role="alert"
          accessibilityLabel={`${props.name} error`}
          class="min-h-0 flex-1 items-center justify-center bg-background p-6"
        >
          <View class="w-full max-w-[420px] gap-3 rounded-2xl corner-squircle border border-destructive/35 bg-card p-5 shadow-lg">
            <View class="flex-row items-center gap-2.5">
              <View class="size-8 shrink-0 items-center justify-center rounded-lg corner-squircle bg-destructive/15">
                <Icon name="alert" size={16} color={token("dev-negative")} />
              </View>
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="text-sm font-semibold text-foreground">{`${props.name} couldn’t render`}</Text>
                <Text class="text-xs text-muted-foreground">Other panes are unaffected.</Text>
              </View>
            </View>
            <Text class="rounded-lg corner-squircle border border-border bg-muted px-3 py-2 font-mono text-(length:--text-meta) text-pretty text-muted-foreground">
              {errorMessage(error)}
            </Text>
            <View class="flex-row items-center justify-end">
              <Button variant="default" size="sm" accessibilityLabel={`Retry ${props.name}`} onPress={reset}>
                <Icon name="refresh" size={12} />
                <Text class="text-xs font-medium text-foreground">Reload Pane</Text>
              </Button>
            </View>
          </View>
        </View>
      )}
    >
      {props.children}
    </ErrorBoundary>
  );
}
