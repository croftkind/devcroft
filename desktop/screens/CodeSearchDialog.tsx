import { token, List, View, batch, cleanup, computed, effect, keymap, signal, windowSize, type InputRef } from "nsh";
import { Text, Input } from "./fontScale";
import { Button, Dialog, DialogSurface } from "../ui";
import { ContentHost, type FileSearchMatchDto } from "devcroft/native";
import { registerShortcutScope, type StatusBarShortcut } from "./navigation/navigationStore";
import { Icon } from "./workspaceUI";

export const quickOpenShortcut = "mod+p";
export const codeSearchShortcut = "mod+shift+f";

export type CodeSearchMode = "quick-open" | "search";

type QuickOpenCandidate = {
  workspaceRepoId: string;
  repoName: string;
  relPath: string;
};

export function CodeSearchDialog(props: {
  mode: CodeSearchMode;
  workspaceId: string;
  sessionId: string;
  repos: { workspaceRepoId: string; repoName: string }[];
  onOpenFile: (workspaceRepoId: string, relPath: string) => void;
  onClose: () => void;
}) {
  const query = signal("");
  const caseSensitive = signal(false);
  const selected = signal(0);
  const loading = signal(false);
  const error = signal("");
  const fileResults = signal<QuickOpenCandidate[]>([]);
  const textMatches = signal<FileSearchMatchDto[]>([]);
  const truncated = signal(false);
  let input: InputRef | undefined;

  const scope = () => (props.sessionId ? "session_repo" : "workspace_root");

  effect(() => {
    const q = query().trim();
    const cs = caseSensitive();
    const mode = props.mode;
    const wsId = props.workspaceId;
    const sessionId = props.sessionId;
    const repos = props.repos;
    if (!wsId || repos.length === 0) {
      fileResults.set([]);
      textMatches.set([]);
      return;
    }

    let cancelled = false;
    const delay = mode === "search" ? 120 : 50;
    const timer = setTimeout(() => {
      if (mode === "search" && !q) {
        batch(() => {
          textMatches.set([]);
          truncated.set(false);
          loading.set(false);
          error.set("");
        });
        return;
      }
      loading.set(true);
      error.set("");
      if (mode === "quick-open") {
        void (async () => {
          const perRepo = await Promise.all(
            repos.map(async (repo) => {
              try {
                const res = await ContentHost.listFiles({
                  workspaceId: wsId,
                  scope: scope(),
                  sessionId,
                  workspaceRepoId: repo.workspaceRepoId,
                  relPrefix: "",
                  maxEntries: 200,
                  query: q,
                }
                );
                const items: QuickOpenCandidate[] = [];
                for (const entry of res.entries) {
                  if (!entry.isDir) {
                    items.push({
                      workspaceRepoId: repo.workspaceRepoId,
                      repoName: repo.repoName,
                      relPath: entry.relPath,
                    });
                  }
                }
                return { items, truncated: res.truncated };
              } catch {
                // Skip repos that are unavailable or not yet ready.
                return { items: [] as QuickOpenCandidate[], truncated: false };
              }
            }),
          );
          if (cancelled) return;
          const collected: QuickOpenCandidate[] = [];
          let anyTrunc = false;
          for (const part of perRepo) {
            if (part.truncated) anyTrunc = true;
            for (const item of part.items) {
              collected.push(item);
              if (collected.length >= 80) break;
            }
            if (collected.length >= 80) break;
          }
          batch(() => {
            fileResults.set(collected);
            truncated.set(anyTrunc);
            selected.set(0);
            loading.set(false);
          });
        })();
      } else {
        void ContentHost.searchFiles({
          workspaceId: wsId,
          scope: scope(),
          sessionId,
          workspaceRepoId: "",
          query: q,
          caseSensitive: cs,
          maxMatches: 200,
        })
          .then((res) => {
            if (cancelled) return;
            batch(() => {
              textMatches.set(res.matches);
              truncated.set(res.truncated);
              selected.set(0);
              loading.set(false);
            });
          })
          .catch((err) => {
            if (cancelled) return;
            batch(() => {
              error.set(err instanceof Error ? err.message : String(err));
              textMatches.set([]);
              loading.set(false);
            });
          });
      }
    }, delay);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  });

  const itemCount = computed(() =>
    props.mode === "quick-open" ? fileResults().length : textMatches().length,
  );
  const selectedIndex = () => Math.max(0, Math.min(selected(), itemCount() - 1));

  const move = (delta: number) => {
    const count = itemCount();
    if (count === 0) return;
    selected.set((selectedIndex() + delta + count) % count);
    input?.focus();
  };

  const openSelected = () => {
    const idx = selectedIndex();
    if (props.mode === "quick-open") {
      const item = fileResults()[idx];
      if (!item) return;
      props.onClose();
      props.onOpenFile(item.workspaceRepoId, item.relPath);
    } else {
      const item = textMatches()[idx];
      if (!item) return;
      props.onClose();
      props.onOpenFile(item.workspaceRepoId, item.relPath);
    }
  };

  cleanup(
    keymap.bind(
      {
        down: () => move(1),
        up: () => move(-1),
        "ctrl+j": () => move(1),
        "ctrl+k": () => move(-1),
        "alt+c": () => {
          if (props.mode === "search") caseSensitive.update((v) => !v);
        },
      },
      { when: "always", overFocused: true, repeat: true },
    ),
  );

  cleanup(
    registerShortcutScope({
      id: "code-search-dialog",
      shortcuts: () => {
        const left: StatusBarShortcut[] = [
          { key: "↑/↓", label: "Move" },
          { key: "↵", label: "Open" },
        ];
        if (props.mode === "search") {
          left.push({ key: keymap.label("alt+c"), label: caseSensitive() ? "Case: on" : "Case: off" });
        }
        return { left, right: [{ key: "esc", label: "Close" }] };
      },
    }),
  );

  const top = () => Math.min(130, Math.round(windowSize().height * 0.1));

  return (
    <Dialog
      open
      onOpenChange={({ open }) => {
        if (!open) props.onClose();
      }}
      backdropClass="bg-dev-scrim"
      class="absolute inset-0 items-center"
      style={{ paddingTop: top() }}
      accessibilityLabel={props.mode === "quick-open" ? "Quick Open File" : "Search in Files"}
    >
      <DialogSurface class="w-[620px] max-w-[92%] max-h-full">
        <View class="flex-row items-center gap-2 border-b border-dev-outline px-3.5 py-2.5">
          <Icon name="search" size={14} color={token("dev-link")} />
          <Input
            ref={(r) => {
              input = r;
            }}
            autoFocus
            accessibilityLabel={props.mode === "quick-open" ? "Quick open file query" : "Search in files query"}
            value={query()}
            onChange={({ value }) => query.set(value)}
            submitBehavior="submit"
            onSubmit={openSelected}
            placeholder={
              props.mode === "quick-open"
                ? "Jump to file by name or path…"
                : "Search text across repository files…"
            }
            class="min-w-0 flex-1 bg-transparent text-(length:--text-ui) text-dev-foreground"
          />
          {props.mode === "search" && (
            <Button embedded
              accessibilityLabel="Toggle case sensitive search"
              onPress={() => caseSensitive.set(!caseSensitive())}
              class={`h-6 items-center justify-center rounded border px-1.5 ${
                caseSensitive()
                  ? "border-dev-link/35 bg-dev-link/10"
                  : "border-dev-outline bg-dev-card hover:bg-dev-glass-hover"
              }`}
            >
              <Text class={`font-mono text-(length:--text-meta) font-semibold ${caseSensitive() ? "text-dev-link" : "text-dev-muted"}`}>
                Aa
              </Text>
            </Button>
          )}
          <Text class="font-mono text-(length:--text-meta) text-dev-caption">
            {props.sessionId ? "Session" : "Workspace"}
          </Text>
        </View>

        {error() && (
          <View class="border-b border-dev-negative/35 bg-dev-negative/10 px-3.5 py-2">
            <Text role="alert" class="text-xs text-dev-error-label">{error()}</Text>
          </View>
        )}

        {loading() && itemCount() === 0 ? (
          <View class="px-3 py-6">
            <Text class="text-center text-xs text-dev-muted">Searching…</Text>
          </View>
        ) : props.mode === "quick-open" ? (
          <List
            each={fileResults()}
            keyExtractor={(item) => `${item.workspaceRepoId}:${item.relPath}`}
            estimatedItemSize={32}
            style={{ height: Math.min(420, Math.max(140, windowSize().height - 260)) }}
            contentClass="p-1.5 gap-0.5"
            empty={
              <View class="px-3 py-6">
                <Text class="text-center text-xs text-dev-muted">No matching files.</Text>
              </View>
            }
          >
            {(item, idx) => (
              <Button embedded
                accessibilityLabel={`Open ${item().repoName}/${item().relPath}`}
                onPress={() => {
                  props.onClose();
                  props.onOpenFile(item().workspaceRepoId, item().relPath);
                }}
                class={`flex-row items-center gap-2 rounded-lg px-2.5 py-1.5 ${
                  idx() === selectedIndex() ? "bg-dev-link/10" : "hover:bg-dev-glass-hover"
                }`}
              >
                <Icon name="file" size={12} color={token("dev-link")} />
                <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-(length:--text-meta) text-dev-foreground">
                  {item().relPath}
                </Text>
                <Text class="shrink-0 font-mono text-(length:--text-meta) text-dev-muted">{item().repoName}</Text>
              </Button>
            )}
          </List>
        ) : (
          <List
            each={textMatches()}
            keyExtractor={(match, idx) => `${match.workspaceRepoId}:${match.relPath}:${match.lineNumber}:${idx}`}
            estimatedItemSize={44}
            style={{ height: Math.min(420, Math.max(140, windowSize().height - 260)) }}
            contentClass="p-1.5 gap-0.5"
            empty={
              <View class="px-3 py-6">
                <Text class="text-center text-xs text-dev-muted">
                  {query().trim() ? "No matches found." : "Type to search across files."}
                </Text>
              </View>
            }
          >
            {(match, idx) => (
              <Button embedded
                accessibilityLabel={`Match ${match().repoName}/${match().relPath}:${match().lineNumber}`}
                onPress={() => {
                  props.onClose();
                  props.onOpenFile(match().workspaceRepoId, match().relPath);
                }}
                class={`gap-0.5 rounded-lg px-2.5 py-1.5 ${
                  idx() === selectedIndex() ? "bg-dev-link/10" : "hover:bg-dev-glass-hover"
                }`}
              >
                <View class="flex-row items-center gap-2">
                  <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-(length:--text-meta) font-medium text-dev-link">
                    {match().repoName}/{match().relPath}:{match().lineNumber}
                  </Text>
                </View>
                <Text class="line-clamp-1 font-mono text-(length:--text-meta) text-dev-body">{match().lineText}</Text>
              </Button>
            )}
          </List>
        )}

        <View class="flex-row items-center justify-between border-t border-dev-outline bg-dev-glass-hover px-3.5 py-1.5">
          <Text class="text-(length:--text-meta) text-dev-caption">
            {itemCount()} {props.mode === "quick-open" ? "files" : "matches"}
            {truncated() ? " (more available — refine query)" : ""}
          </Text>
          <Text class="text-(length:--text-meta) text-dev-caption">↑↓ navigate · Enter open · Esc close</Text>
        </View>
      </DialogSurface>
    </Dialog>
  );
}
