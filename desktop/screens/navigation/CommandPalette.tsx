import { List, View, batch, cleanup, computed, effect, keymap, resource, signal, windowSize, type InputRef, type ListRef } from "nsh";
import { Text, Input } from "../fontScale";
import { Button, Dialog } from "nsh/base";
import { ContentHost, TaskHost, WikiHost, type PullRequestDto, type TaskSummaryDto } from "devcroft-next/native";
import { taskStateToLabel, taskStatusColors } from "../hostUtils";
import { Icon, type IconName } from "../workspaceUI";
import type { ActionRegistry, AppAction } from "./actionRegistry";
import { registerShortcutScope, type KeybindingPreset } from "./navigationStore";

export const commandPaletteShortcut = "mod+j";

export type PaletteFilterMode = "all" | "threads" | "prs" | "wiki" | "commands";

export type PaletteEntry = {
  id: string;
  title: string;
  detail?: string;
  icon: IconName;
  shortcut?: string;
  status?: { label: string; color: string };
  keywords?: string[];
  open: () => void;
};

export type PaletteGroup = {
  title: string;
  kind: "destination" | "thread" | "task" | "pr" | "wiki" | "command";
  entries: PaletteEntry[];
};

const FILTER_CHIPS: { mode: PaletteFilterMode; prefix: string; label: string }[] = [
  { mode: "all", prefix: "", label: "All" },
  { mode: "threads", prefix: "@", label: "@ Threads" },
  { mode: "prs", prefix: "#", label: "# PRs" },
  { mode: "wiki", prefix: "/", label: "/ Wiki" },
  { mode: "commands", prefix: ">", label: "> Commands" },
];

function parseQuery(raw: string): { mode: PaletteFilterMode; term: string } {
  const trimmedStart = raw.trimStart();
  if (trimmedStart.startsWith(">")) return { mode: "commands", term: trimmedStart.slice(1).trim() };
  if (trimmedStart.startsWith("@")) return { mode: "threads", term: trimmedStart.slice(1).trim() };
  if (trimmedStart.startsWith("#")) return { mode: "prs", term: trimmedStart.slice(1).trim() };
  if (trimmedStart.startsWith("/")) return { mode: "wiki", term: trimmedStart.slice(1).trim() };
  return { mode: "all", term: trimmedStart.trim() };
}

function prStatusBadge(pr: PullRequestDto): { label: string; color: string } {
  if (pr.isDraft) return { label: "Draft", color: "#8c8c9a" };
  const lower = pr.state.toLowerCase();
  if (lower === "merged") return { label: "Merged", color: "#a78bfa" };
  if (lower === "closed") return { label: "Closed", color: "#e57373" };
  return { label: "Open", color: "#6cd09d" };
}

function taskStatusBadge(task: TaskSummaryDto): { label: string; color: string } {
  const label = taskStateToLabel(task.status);
  return { label, color: taskStatusColors[label] ?? "#8c8c9a" };
}

export function CommandPalette(props: {
  groups: PaletteGroup[];
  registry: ActionRegistry;
  preset: KeybindingPreset;
  workspaceId?: string;
  repoNameById?: Record<string, string>;
  initialQuery?: string;
  onClose: () => void;
  onOpenWiki?: (slug: string) => void;
  onOpenPullRequest?: (workspaceId: string, pullRequestId: string) => void;
  onOpenTask?: (taskId: string) => void;
}) {
  const query = signal(props.initialQuery ?? "");
  const selected = signal(0);
  const wikiResult = signal<{ key: string; entries: PaletteEntry[] }>({ key: "", entries: [] });

  const parsed = computed(() => parseQuery(query()));
  const wikiQueryKey = computed(() => {
    const { mode, term } = parsed();
    if (mode !== "all" && mode !== "wiki") return "";
    if (!term && mode !== "wiki") return "";
    return `${mode}:${term}`;
  });
  const wikiEntries = computed(() => {
    const key = wikiQueryKey();
    const current = wikiResult();
    return key && current.key === key ? current.entries : [];
  });

  // Load workspace pull requests once when palette opens for a workspace
  const prResource = resource(
    () => (props.workspaceId && props.onOpenPullRequest ? { wsId: props.workspaceId, openPr: props.onOpenPullRequest } : false as const),
    async ({ wsId, openPr }) => {
      try {
        const prs = await ContentHost.listPullRequests({
          workspaceId: wsId,
          state: "",
          watchedOnly: false,
          sessionId: "",
          author: "",
          participatingOnly: false,
          workspaceRepoId: "",
        });
        const repoNames = props.repoNameById ?? {};
        return prs.map((pr): PaletteEntry => {
          const repo = repoNames[pr.workspaceRepoId] ?? "";
          const detail = [repo, `#${pr.prNumber}`, pr.author ? `@${pr.author}` : ""].filter(Boolean).join(" · ");
          return {
            id: `pr:${pr.pullRequestId}`,
            title: pr.title,
            detail,
            icon: "branch",
            status: prStatusBadge(pr),
            keywords: [String(pr.prNumber), `#${pr.prNumber}`, pr.headRef, pr.baseRef, pr.author, repo],
            open: () => openPr(wsId, pr.pullRequestId),
          };
        });
      } catch {
        return [] as PaletteEntry[];
      }
    },
    { initialValue: [] as PaletteEntry[] },
  );
  const prEntries = () => prResource();

  // Load workspace tasks once when palette opens for a workspace
  const taskResource = resource(
    () => (props.workspaceId && props.onOpenTask ? { wsId: props.workspaceId, openTask: props.onOpenTask } : false as const),
    async ({ wsId, openTask }) => {
      try {
        const tasks = await TaskHost.list({ workspaceId: wsId, includeArchived: false });
        return tasks
          .filter((task) => !task.archivedAtMs && !task.parentTaskId)
          .map((task): PaletteEntry => ({
            id: `task:${task.taskId}`,
            title: `#${task.taskNumber} ${task.title}`,
            detail: task.progress?.checklistTotal
              ? `${task.progress.checklistDone}/${task.progress.checklistTotal} criteria`
              : "Task",
            icon: "checkCircle",
            status: taskStatusBadge(task),
            keywords: [String(task.taskNumber), `#${task.taskNumber}`, task.status, taskStateToLabel(task.status)],
            open: () => openTask(task.taskId),
          }));
      } catch {
        return [] as PaletteEntry[];
      }
    },
    { initialValue: [] as PaletteEntry[] },
  );
  const taskEntries = () => taskResource();

  // Live Wiki FTS5 search (and full list when explicitly in `/` mode with empty query)
  effect(() => {
    const { mode, term } = parsed();
    const key = wikiQueryKey();
    const open = props.onOpenWiki;
    wikiResult.set({ key: "", entries: [] });
    if (!open || !key) {
      return;
    }
    let active = true;
    const delay = mode === "wiki" && !term ? 0 : 90;
    const timer = setTimeout(() => {
      const req = term ? WikiHost.search(term, "", 15) : WikiHost.list("");
      void req
        .then((matches) => {
          if (!active) return;
          wikiResult.set({
            key,
            entries: matches.slice(0, 20).map((entry) => ({
              id: `wiki:${entry.slug}`,
              title: entry.title,
              detail: entry.slug,
              icon: "book",
              open: () => open(entry.slug),
            })),
          });
        })
        .catch(() => {
          if (!active) return;
          wikiResult.set({ key: "", entries: [] });
        });
    }, delay);
    return () => { active = false; clearTimeout(timer); };
  });

  const actionGroup = computed<PaletteGroup>(() => {
    const actions: AppAction[] = props.registry.list();
    return {
      title: "Commands",
      kind: "command",
      entries: actions.map((action) => ({
        id: `action:${action.id}`,
        title: action.title,
        detail: action.subtitle ?? action.category,
        icon: action.icon,
        shortcut: props.registry.shortcutLabel(action, props.preset) || undefined,
        keywords: [action.id, action.category, ...(action.keywords ?? [])],
        open: () => action.run(),
      })),
    };
  });

  const groups = computed<PaletteGroup[]>(() => {
    const { mode, term } = parsed();
    const words = term.toLowerCase().split(/\s+/).filter(Boolean);

    const filterGroup = (group: PaletteGroup): PaletteGroup | null => {
      const entries = group.entries.filter((entry) => {
        if (!words.length) return true;
        const text = `${group.title} ${entry.title} ${entry.detail ?? ""} ${entry.status?.label ?? ""} ${(entry.keywords ?? []).join(" ")}`.toLowerCase();
        return words.every((word) => text.includes(word));
      });
      return entries.length ? { ...group, entries } : null;
    };

    const taskGroup: PaletteGroup | null = taskEntries().length
      ? { title: "Tasks", kind: "task", entries: taskEntries() }
      : null;

    const prGroup: PaletteGroup | null = prEntries().length
      ? { title: "Pull Requests", kind: "pr", entries: prEntries() }
      : null;

    const wikiGroup: PaletteGroup | null = wikiEntries().length
      ? { title: "Wiki Pages", kind: "wiki", entries: wikiEntries() }
      : null;

    if (mode === "commands") {
      const filtered = filterGroup(actionGroup());
      return filtered ? [filtered] : [];
    }
    if (mode === "threads") {
      return props.groups
        .filter((g) => g.kind === "thread")
        .map(filterGroup)
        .filter((g): g is PaletteGroup => g !== null);
    }
    if (mode === "prs") {
      const candidates = [
        ...props.groups.filter((g) => g.kind === "pr"),
        ...(prGroup ? [prGroup] : []),
      ];
      return candidates.map(filterGroup).filter((g): g is PaletteGroup => g !== null);
    }
    if (mode === "wiki") {
      return wikiGroup ? [wikiGroup] : [];
    }

    // Unified ("all") mode: destinations, threads, PRs, Wiki FTS5, and commands
    const local = props.groups
      .map(filterGroup)
      .filter((g): g is PaletteGroup => g !== null);
    const out: PaletteGroup[] = [...local];
    if (taskGroup) {
      const filteredTasks = filterGroup(taskGroup);
      if (filteredTasks) out.push(filteredTasks);
    }
    if (prGroup) {
      const filteredPrs = filterGroup(prGroup);
      if (filteredPrs) out.push(filteredPrs);
    }
    if (wikiGroup) {
      out.push(wikiGroup);
    }
    const filteredActions = filterGroup(actionGroup());
    if (filteredActions && (words.length > 0 || !out.length)) {
      out.push(filteredActions);
    }
    return out;
  });

  type PaletteRow =
    | { kind: "header"; id: string; title: string }
    | { kind: "entry"; id: string; entry: PaletteEntry };

  const rows = computed<PaletteRow[]>(() => {
    const out: PaletteRow[] = [];
    for (const group of groups()) {
      out.push({ kind: "header", id: `header:${group.kind}:${group.title}`, title: group.title });
      for (const entry of group.entries) {
        out.push({ kind: "entry", id: entry.id, entry });
      }
    }
    return out;
  });

  const results = computed(() => groups().flatMap(({ entries }) => entries));
  const selectedIndex = () => Math.max(0, Math.min(selected(), results().length - 1));
  const active = () => results()[selectedIndex()];
  let input: InputRef | undefined;
  let list: ListRef | undefined;
  const top = () => Math.min(140, Math.round(windowSize().height * 0.11));

  const search = (value: string) => batch(() => {
    query.set(value);
    wikiResult.set({ key: "", entries: [] });
    selected.set(0);
    list?.scrollToOffset({ offset: 0, animated: false });
  });

  const setPrefixMode = (prefix: string) => {
    const { term } = parsed();
    search(prefix ? `${prefix}${term ? ` ${term}` : ""}` : term);
    input?.focus();
  };

  const move = (delta: number) => {
    const entries = results();
    if (!entries.length) return;
    const next = (selectedIndex() + delta + entries.length) % entries.length;
    selected.set(next);
    const targetId = entries[next].id;
    const rowIdx = rows().findIndex((r) => r.kind === "entry" && r.id === targetId);
    if (rowIdx >= 0) {
      list?.scrollToIndex({ index: rowIdx, animated: false, viewPosition: 0.5 });
    }
    input?.focus();
  };

  const openEntry = (entry: PaletteEntry | undefined) => batch(() => {
    if (!entry) return;
    props.onClose();
    entry.open();
  });

  cleanup(
    keymap.bind(
      {
        down: () => move(1),
        up: () => move(-1),
        "ctrl+n": () => move(1),
        "ctrl+p": () => move(-1),
        "ctrl+j": () => move(1),
        "ctrl+k": () => move(-1),
      },
      { when: "always", overFocused: true, repeat: true },
    ),
  );

  cleanup(
    registerShortcutScope({
      id: "command-palette",
      allowGlobalActions: ["palette.open", "palette.commands"],
      shortcuts: () => ({
        left: [
          { key: "↑/↓", label: "Move" },
          { key: "↵", label: "Open" },
          { key: "@ # / >", label: "Filter" },
        ],
        right: [{ key: "esc", label: "Close" }],
      }),
    }),
  );

  const footerShortcut = () => {
    const modK = keymap.label(commandPaletteShortcut);
    if (props.preset === "neovim") {
      return `: · ${modK}`;
    }
    return modK;
  };

  const emptyMessage = () => {
    const { mode } = parsed();
    if (mode === "commands") return "No matching commands";
    if (mode === "threads") return "No matching sessions or threads";
    if (mode === "prs") return "No matching pull requests";
    if (mode === "wiki") return "No matching Wiki pages";
    return "No matching destinations or commands";
  };

  return (
    <Dialog
      accessibilityLabel="Command Palette"
      animation="fade"
      class="absolute inset-0 items-center justify-start"
      style={{ paddingTop: top() }}
      backdropClass="bg-[#00000099]"
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}
    >
      <View
        class="overflow-hidden rounded-xl corner-squircle border border-[#36363c] bg-[#151518] shadow-xl"
        style={{
          width: Math.min(600, windowSize().width - 32),
          height: Math.min(540, windowSize().height - top() - 18),
        }}
      >
        <View class="h-[46px] shrink-0 flex-row items-center gap-2 border-b border-[#27272c] bg-[#121215] px-3">
          <Icon name="command" size={14} color="#83abf5" />
          <Input
            ref={(node) => { input = node; }}
            autoFocus
            autoCorrect={false}
            submitBehavior="submit"
            accessibilityLabel="Search Command Palette"
            class="h-full min-w-0 flex-1 text-[13px] text-[#ededf2] placeholder:text-[#898997]"
            placeholder="Jump anywhere, or filter with @ threads, # PRs, / wiki, > commands…"
            value={query()}
            onChange={({ value }) => search(value)}
            onSubmit={() => openEntry(active())}
          />
          <Button
            accessibilityLabel="Close Command Palette"
            class="justify-center rounded border border-[#29292f] px-1.5 py-0.5 hover:bg-[#222229]"
            onPress={props.onClose}
          >
            <Text class="font-mono text-[10px] text-[#9b9bab]">Esc</Text>
          </Button>
        </View>

        <View class="shrink-0 flex-row items-center gap-1 border-b border-[#222228] bg-[#111114] px-2.5 py-1.5">
          {FILTER_CHIPS.map((chip) => {
            const isSelected = () => parsed().mode === chip.mode;
            return (
              <Button
                accessibilityLabel={`Filter ${chip.label}`}
                selected={isSelected()}
                onPress={() => setPrefixMode(chip.prefix)}
                class="h-6 items-center justify-center rounded-md border border-transparent px-2 hover:bg-[#1e1e25] selected:border-[#3b4c70] selected:bg-[#182236]"
              >
                <Text class={`font-mono text-[10.5px] ${isSelected() ? "font-semibold text-[#b8d0ff]" : "text-[#8b8b99]"}`}>
                  {chip.label}
                </Text>
              </Button>
            );
          })}
        </View>

        <List
          ref={(node) => { list = node; }}
          each={rows()}
          keyExtractor={(row) => row.id}
          estimatedItemSize={44}
          accessibilityLabel="Command Palette results"
          class="min-h-0 flex-1"
          contentClass="px-1.5 pb-1.5"
          empty={<Text class="px-3 py-5 text-[12px] text-[#a3a3b1]">{emptyMessage()}</Text>}
        >
          {(row) => (
            <View class="min-w-0">
              {() => {
                const current = row();
                if (current.kind === "header") {
                  return (
                    <Text class="px-2.5 pb-1 pt-2.5 text-[10px] font-semibold uppercase text-[#858593]">
                      {current.title}
                    </Text>
                  );
                }
                const entry = current.entry;
                const isActive = () => active()?.id === entry.id;
                return (
                  <Button
                    accessibilityLabel={entry.title}
                    accessibilityHint={entry.detail}
                    selected={isActive()}
                    onPress={() => openEntry(entry)}
                    class="min-h-12 min-w-0 flex-row items-center gap-2.5 rounded-lg border border-transparent px-2.5 py-1.5 hover:bg-[#222227] selected:bg-[#202025] focus-visible:border-[#729ce3]"
                  >
                    <Icon name={entry.icon} size={13} color={isActive() ? "#cbcbd4" : "#898997"} />
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class="line-clamp-1 text-[13px] text-[#ebebf0]">{entry.title}</Text>
                      {entry.detail && <Text class="line-clamp-1 font-mono text-[11px] text-[#8c8c9a]">{entry.detail}</Text>}
                    </View>
                    {entry.status && (
                      <Text class="shrink-0 font-mono text-[10px]" style={{ color: entry.status.color }}>
                        {entry.status.label}
                      </Text>
                    )}
                    {entry.shortcut && (
                      <View class="shrink-0 rounded border border-[#2c2c35] bg-[#101014] px-1.5 py-0.5">
                        <Text class="font-mono text-[10px] text-[#a6a6b6]">{entry.shortcut}</Text>
                      </View>
                    )}
                  </Button>
                );
              }}
            </View>
          )}
        </List>

        <View class="h-8 shrink-0 flex-row items-center justify-between gap-2 border-t border-[#27272c] bg-[#121215] px-3">
          <Text class="font-mono text-[10px] text-[#9393a1]">↑↓ navigate · ↵ run · @ # / &gt; filter</Text>
          <Text class="font-mono text-[10px] text-[#9393a1]">{footerShortcut()} Command Palette</Text>
        </View>
      </View>
    </Dialog>
  );
}
