import { token, Scroll, View, batch, cleanup, computed, effect, signal, untracked, type InputRef, type ViewRef } from "nsh";
import { paneBorderStyle, registerPane } from "./navigation/paneRegistry";
import { setActivePane } from "./navigation/navigationStore";
import { registerShortcutScope } from "./navigation/navigationStore";
import { Button, Menu, MenuItem } from "../ui";
import { SidebarSearch } from "./SidebarSearch";
import { markdownSections } from "./MarkdownPreview";
import { TextView, Text, Input, scaleFont } from "./fontScale";
import {
  Dialog,
  DiffView,
  Editor,
  Tree,
  type EditorRef,
  type TreeItem,
} from "nsh/base";
import {
  WikiHost, type EventSubscription, type WikiDiffDto, type WikiEntryDto,
  type WikiMutationDto, type WikiSummaryDto, type WikiVersionDto,
} from "devcroft/native";
import { nextCommandId } from "./hostUtils";
import {
  Icon,
  type SidebarSlot,
} from "./workspaceUI";
import { WikiButton, RichMarkdownEditor, wikiAssetPrefix } from "./RichMarkdownEditor";
import { suggestWikiSlug, validWikiSlug } from "./wikiLinks";

const fieldClass = "h-8 min-w-0 flex-1 rounded-md border border-dev-divider bg-dev-panel px-2 text-[13px] text-dev-foreground placeholder:text-dev-caption focus-visible:border-dev-focus";
const labelClass = "text-[11px] font-semibold text-dev-muted";
const dialogClass = "min-h-0 w-[900px] max-w-[94%] gap-3 rounded-xl border border-dev-divider bg-dev-panel p-4 shadow-xl";
const rootFolders = "folders";
const rootTags = "tags";

export function wikiTree(entries: WikiSummaryDto[]): TreeItem[] {
  const folders: TreeItem[] = [];
  const byFolder = new Map<string, TreeItem[]>();
  const byTag = new Map<string, TreeItem[]>();
  for (const entry of entries) {
    const parts = entry.slug.split("/");
    let level = folders;
    const path: string[] = [];
    for (const part of parts.slice(0, -1)) {
      path.push(part);
      const id = `folder:${path.join("/")}`;
      let children = byFolder.get(id);
      if (!children) {
        children = [];
        byFolder.set(id, children);
        level.push({ id, label: part, children });
      }
      level = children;
    }
    level.push({ id: `entry:${entry.slug}`, label: entry.title || parts.at(-1)! });
    for (const tag of entry.tags) {
      const group = byTag.get(tag) ?? [];
      group.push({ id: `tag-entry:${tag.length}:${tag}${entry.slug}`, label: entry.title });
      byTag.set(tag, group);
    }
  }
  return [
    { id: rootFolders, label: "Folders", children: folders },
    { id: rootTags, label: "Tags", children: [...byTag].sort(([a], [b]) => a.localeCompare(b))
      .map(([tag, children]) => ({ id: `tag:${tag}`, label: tag, children })) },
  ].filter((group) => group.children.length);
}

function entryFromTreeId(id: string) {
  if (id.startsWith("entry:")) return id.slice("entry:".length);
  const tagEntry = /^tag-entry:(\d+):/.exec(id);
  if (tagEntry) return id.slice(tagEntry[0].length + Number(tagEntry[1]));
}

type Mutation =
  | { kind: "save"; slug: string; source: string }
  | { kind: "delete"; slug: string }
  | { kind: "revert"; slug: string; oid: string; undo: boolean; source: string };

type Conflict = { mutation: Mutation; current?: WikiEntryDto };
type Seed = { markdown: string; raw: string; mode: "rich" | "raw" };
export type WikiPageDraft = {
  slug: string;
  base?: WikiEntryDto;
  original: string;
  title: string;
  tags: string;
  markdown: string;
  raw: string;
  mode: Seed["mode"];
  fresh: boolean;
  folder?: string;
  manualSlug?: boolean;
};

export type WikiTarget = { slug: string };

export function createWikiView(props: {
  onChoose: () => void;
  target?: WikiTarget;
  drafts: Map<string, WikiPageDraft>;
  visible?: boolean;
  onSelectedChange?: (slug: string) => void;
}) {
  const entries = signal<WikiSummaryDto[]>([]);
  const matches = signal<WikiSummaryDto[]>([]);
  const query = signal("");
  const expanded = signal([rootFolders]);
  const selected = signal("");
  effect(() => {
    const id = selected();
    props.onSelectedChange?.(entryFromTreeId(id) ?? "");
  });
  const draft = signal<WikiPageDraft>();
  const seed = signal<Seed>();
  const dirty = signal(false);
  const busy = signal(false);
  const pasting = signal(false);
  const locked = () => busy() || pasting();
  const loading = signal(false);
  const error = signal("");
  const notice = signal("");
  const conflict = signal<Conflict>();
  const compare = signal(false);
  const versions = signal<WikiVersionDto[]>();
  const diff = signal<{ version: WikiVersionDto; change: WikiDiffDto }>();
  const confirming = signal<Mutation>();
  let selectionRequest = 0;
  let listRequest = 0;
  let searchRequest = 0;
  let searchInputRef: InputRef | undefined;
  let treeContainerRef: ViewRef | undefined;
  let bodyContainerRef: ViewRef | undefined;
  let focusWikiRichEditor: ((heading?: number) => void) | undefined;

  effect(() => {
    if (props.visible === false) return;
    const isVis = () => props.visible !== false;
    const visibleList = () => (query().trim() ? matches() : entries());
    const unregTree = registerPane({
      id: "wiki-tree",
      isVisible: isVis,
      focusTarget: () => treeContainerRef,
      move: (delta) => {
        const list = visibleList();
        if (!list.length) return;
        const curSlug = selected().startsWith("entry:") ? selected().slice(6) : "";
        const idx = Math.max(0, list.findIndex((e) => e.slug === curSlug));
        const next = list[Math.max(0, Math.min(list.length - 1, idx + delta))];
        if (next) {
          selected.set(`entry:${next.slug}`);
        }
      },
      top: () => {
        const first = visibleList()[0];
        if (first) selected.set(`entry:${first.slug}`);
      },
      bottom: () => {
        const list = visibleList();
        const last = list[list.length - 1];
        if (last) selected.set(`entry:${last.slug}`);
      },
      activate: () => {
        const curSlug = selected().startsWith("entry:") ? selected().slice(6) : visibleList()[0]?.slug;
        if (curSlug) {
          void load(curSlug);
          setActivePane("wiki-body");
        }
      },
      focusFilter: () => {
        searchInputRef?.focus();
        return true;
      },
      itemShortcutLabels: { n: "New page" },
      canItemAction: { n: () => !locked() },
      itemActions: { n: () => { if (!locked()) void load(""); } },
    });
    const unregBody = registerPane({
      id: "wiki-body",
      isVisible: isVis,
      focusTarget: () => bodyContainerRef,
      focus: () => {
        if (mode() === "rich" && focusWikiRichEditor) {
          focusWikiRichEditor();
        } else if (rawEditor) {
          rawEditor.focus();
        } else {
          bodyContainerRef?.focus();
        }
      },
      primaryInput: () => {
        if (mode() === "rich" && focusWikiRichEditor) {
          focusWikiRichEditor();
          return true;
        }
        if (rawEditor) {
          rawEditor.focus();
          return true;
        }
        return false;
      },
      itemShortcutLabels: { e: "Toggle mode" },
      canItemAction: { e: () => Boolean(hasDraft() && editing()) },
      itemActions: { e: () => { if (hasDraft() && editing()) void toggleMode(); } },
    });
    return () => {
      unregTree();
      unregBody();
    };
  });

  effect(() => {
    if (props.visible === false) return;
    const dialogKind = conflict() ? "conflict" : confirming() ? "confirm" : versions() ? "history" : "";
    if (!dialogKind) return;
    return registerShortcutScope({
      id: `wiki-${dialogKind}-dialog`,
      shortcuts: () => ({
        left: [],
        right: [{ key: "esc", label: "Close" }],
      }),
    });
  });
  let historyRequest = 0;
  let active = true;
  let subscription: EventSubscription | undefined;
  let reconnect: ReturnType<typeof setTimeout> | undefined;
  let rawEditor: EditorRef | undefined;
  let lastAttempt: { payload: string; id: string } | undefined;

  const keyFor = (value: WikiPageDraft) => value.fresh ? "" : value.slug;
  let attemptedDraft: WikiPageDraft | undefined;
  const update = (patch: Partial<WikiPageDraft>) => {
    const value = draft();
    if (!value) return;
    const updated = { ...value, ...patch };
    if (updated.fresh && !updated.manualSlug) updated.slug = suggestWikiSlug(updated.title, updated.folder);
    draft.set(updated);
    dirty.set(true);
    props.drafts.set(keyFor(updated), updated);
    notice.set("");
  };
  const resetSeed = (value: WikiPageDraft) => {
    seed.set({ markdown: value.markdown, raw: value.raw, mode: value.mode });
  };
  const applyEntry = (slug: string, entry: WikiEntryDto | undefined, fresh: boolean, restore?: WikiPageDraft) => {
    const value = restore ?? {
      slug, base: entry, original: entry?.source ?? "", title: entry?.summary.title ?? "",
      tags: entry?.summary.tags.join(", ") ?? "", markdown: entry?.markdown ?? "",
      raw: entry?.source ?? "", mode: "rich", fresh,
    };
    draft.set(value);
    dirty.set(!!restore);
    resetSeed(value);
  };

  const load = async (slug: string, refresh = false) => {
    if (locked()) return;
    const request = ++selectionRequest;
    if (!refresh) {
      batch(() => {
        selected.set(slug ? `entry:${slug}` : "");
        draft.set(undefined);
        loading.set(true);
        error.set("");
        notice.set("");
        conflict.set(undefined);
        versions.set(undefined);
        diff.set(undefined);
      });
      if (slug) {
        const parts = slug.split("/").slice(0, -1);
        const parents = parts.map((_, index) => `folder:${parts.slice(0, index + 1).join("/")}`);
        expanded.update((current) => [...new Set([...current, rootFolders, ...parents])]);
      }
    }
    try {
      const entry = slug ? (await WikiHost.get(slug)) ?? undefined : undefined;
      if (!active || request !== selectionRequest || (refresh && (dirty() || locked()))) return;
      if (refresh && entry?.contentSha256 === draft()?.base?.contentSha256) {
        const value = draft();
        if (value && entry) draft.set({ ...value, base: entry });
        return;
      }
      applyEntry(slug, entry, !slug, refresh ? undefined : props.drafts.get(slug));
    } catch (cause) {
      if (active && request === selectionRequest) error.set(String(cause));
    } finally {
      if (active && request === selectionRequest) loading.set(false);
    }
  };

  const refreshList = async () => {
    const request = ++listRequest;
    try {
      const result = await WikiHost.list("");
      if (active && request === listRequest) entries.set(result);
    } catch (cause) {
      if (active && request === listRequest) error.set(String(cause));
    }
  };
  effect(() => {
    const term = query().trim();
    const request = ++searchRequest;
    entries(); // Re-run the active FTS query after an event or local write.
    if (!term) return;
    matches.set([]);
    const timer = setTimeout(() => {
      void WikiHost.search(term, "", 100).then((result) => {
        if (active && request === searchRequest) matches.set(result);
      }).catch((cause) => {
        if (active && request === searchRequest) error.set(String(cause));
      });
    }, 90);
    return () => clearTimeout(timer);
  });

  const subscribe = async () => {
    try {
      const stream = await WikiHost.subscribe((event) => {
        if (!active) return;
        void refreshList();
        const value = draft();
        if (!value || value.fresh || dirty() || locked()) return;
        if (event.resnapshotRequired || event.kind === "wiki_entry_changed") {
          void load(value.slug, true);
        }
      }, () => {
        if (active) reconnect = setTimeout(() => { void subscribe(); }, 1000);
      });
      if (active) subscription = stream;
      else stream?.close?.();
    } catch {
      if (active) reconnect = setTimeout(() => { void subscribe(); }, 1000);
    }
  };
  void refreshList();
  void subscribe();
  cleanup(() => {
    active = false;
    subscription?.close?.();
    if (reconnect !== undefined) clearTimeout(reconnect);
  });

  const clearSelection = () => {
    if (locked()) return;
    ++selectionRequest;
    batch(() => {
      selected.set("");
      draft.set(undefined);
      loading.set(false);
      error.set("");
      notice.set("");
      conflict.set(undefined);
      versions.set(undefined);
      diff.set(undefined);
    });
  };

  let pendingTarget: WikiTarget | undefined;
  effect(() => {
    const target = props.target;
    if (!target || target === pendingTarget) return;
    if (locked()) return;
    pendingTarget = target;
    if (target.slug) {
      untracked(() => { void load(target.slug); });
    } else {
      untracked(() => { clearSelection(); });
    }
  });

  const materialize = async (value: WikiPageDraft, slug: string) => {
    if (value.mode === "raw") {
      const source = await rawEditor?.value() ?? value.raw;
      return WikiHost.inspect(slug, source, null);
    }
    return WikiHost.inspect(slug, value.original, {
      title: value.title,
      tags: value.tags.split(",").map((tag) => tag.trim()).filter(Boolean),
      markdown: value.fresh ? value.markdown.replace(
        /(!\[[^\n]*?\]\()(?:\.\.\/)+assets\/([a-f0-9]{64}\.(?:png|jpg|gif|webp))(?=[\s)])/g,
        (_, open, name) => open + wikiAssetPrefix(slug) + name,
      ) : value.markdown,
    });
  };
  const toggleMode = async () => {
    const value = draft();
    if (!value || locked()) return;
    busy.set(true);
    error.set("");
    try {
      const inspected = await materialize(value, validWikiSlug(value.slug) ? value.slug : "draft");
      if (!active) return;
      const changed: WikiPageDraft = {
        ...value, original: inspected.source, raw: inspected.source, markdown: inspected.markdown,
        title: inspected.summary.title, tags: inspected.summary.tags.join(", "),
        mode: value.mode === "raw" ? "rich" : "raw",
      };
      draft.set(changed);
      if (dirty()) props.drafts.set(keyFor(changed), changed);
      resetSeed(changed);
    } catch (cause) {
      if (active) error.set(String(cause));
    } finally {
      if (active) busy.set(false);
    }
  };

  const mutate = async (mutation: Mutation, expected: string, autosave = false) => {
    const payload = JSON.stringify([mutation, expected]);
    const id = lastAttempt?.payload === payload ? lastAttempt.id : nextCommandId("wiki");
    lastAttempt = { payload, id };
    let result: WikiMutationDto;
    if (mutation.kind === "save") result = await WikiHost.save(id, mutation.slug, mutation.source, expected);
    else if (mutation.kind === "delete") result = await WikiHost.delete(id, mutation.slug, expected);
    else result = await WikiHost.revert(id, mutation.slug, mutation.oid, mutation.undo, expected);
    lastAttempt = undefined;
    if (!active) return;
    if (result.conflict) {
      conflict.set({ mutation, current: result.entry ?? undefined });
      return;
    }
    const value = draft();
    if (value) props.drafts.delete(keyFor(value));
    batch(() => {
      selected.set(`entry:${mutation.slug}`);
      if (autosave && value && result.entry) {
        // Preserve the mounted editor, selection and undo stack across background saves.
        draft.set({ ...value, fresh: false, slug: mutation.slug, base: result.entry, original: result.entry.source,
          raw: result.entry.source, markdown: result.entry.markdown });
        dirty.set(false);
      } else {
        applyEntry(mutation.slug, result.entry ?? undefined, false);
      }
      notice.set(mutation.kind === "save" ? "Saved" : mutation.kind === "delete" ? "Deleted. History is still available." : "Saved a new history version.");
      conflict.set(undefined);
      compare.set(false);
      confirming.set(undefined);
      versions.set(undefined);
      diff.set(undefined);
    });
    void refreshList();
  };

  const perform = async (action: () => Promise<void>) => {
    if (locked()) return;
    busy.set(true);
    error.set("");
    try {
      await action();
    } catch (cause) {
      if (active) error.set(String(cause));
    } finally {
      if (active) busy.set(false);
    }
  };
  const save = (autosave = false) => {
    const value = draft();
    if (!value) return;
    const slug = value.slug.trim();
    if (!validWikiSlug(slug)) {
      error.set("Enter a slug such as handbook/getting-started. Use letters, numbers, hyphens, and underscores.");
      return;
    }
    attemptedDraft = value;
    void perform(async () => {
      const entry = await materialize(value, slug);
      await mutate({ kind: "save", slug, source: entry.source }, value.base?.contentSha256 ?? "", autosave);
    });
  };

  effect(() => {
    const value = draft();
    if (props.visible === false || !value || !dirty() || locked() || loading() || confirming() || versions() || conflict()
      || attemptedDraft === value || !validWikiSlug(value.slug.trim())) return;
    if (value.fresh && !(value.mode === "raw" ? value.raw : value.title).trim()) return;
    const timer = setTimeout(() => {
      if (active && value === draft()) save(true);
    }, 900);
    return () => clearTimeout(timer);
  });

  const openHistory = async (slug: string) => {
    const request = ++historyRequest;
    versions.set([]);
    diff.set(undefined);
    try {
      const history = await WikiHost.history(slug);
      if (active && request === historyRequest) versions.set(history);
    } catch (cause) {
      if (active && request === historyRequest) error.set(String(cause));
    }
  };
  const showDiff = async (slug: string, version: WikiVersionDto) => {
    const request = ++historyRequest;
    try {
      const change = await WikiHost.diff(slug, version.commitOid);
      if (active && request === historyRequest) diff.set({ version, change });
    } catch (cause) {
      if (active && request === historyRequest) error.set(String(cause));
    }
  };
  const closeHistory = () => {
    historyRequest += 1;
    versions.set(undefined);
    diff.set(undefined);
  };

  const hasDraft = computed(() => !!draft());
  const mode = computed(() => draft()?.mode);
  const fresh = computed(() => draft()?.fresh ?? false);
  const editing = () => hasDraft() && !locked() && !loading();
  const sidebar: SidebarSlot = {
    pane: () => "wiki-tree",
    create: () => { if (!locked()) { props.onChoose(); void load(""); } },
    createDisabled: locked,
    render: () => (
      <View class="min-h-0 flex-1 gap-2 px-2">
        <View
          ref={(node) => { treeContainerRef = node; }}
          focusable
          class="flex-row items-center justify-between"
          onFocusIn={() => setActivePane("wiki-tree")}
        >
          <SidebarSearch inputRef={(node) => { searchInputRef = node; }} label="Search Wiki"
            placeholder="Search Wiki…" value={query()} onChange={query.set} />
        </View>
        <View class="min-h-0 flex-1">
        {query().trim() ? (
          <Scroll class="min-h-0 flex-1" contentClass="gap-1">
            {matches().map((result) => (
              <View class="items-start gap-0.5">
                <WikiButton
                  label={result.title}
                  onPress={() => { props.onChoose(); void load(result.slug); }}
                  disabled={locked()}
                />
                <Text class="px-1 font-mono text-[10px] text-dev-muted">{result.slug}</Text>
              </View>
            ))}
            {!matches().length && <Text class="p-1 text-[11px] text-dev-muted">No matches</Text>}
          </Scroll>
        ) : (
          <Tree accessibilityLabel="Wiki folders and tags" class="min-h-0 flex-1" items={wikiTree(entries())}
            selected={selected() || null} expanded={expanded()} onExpandedChange={({ expanded: value }) => expanded.set(value)}
            itemClass="rounded-md text-dev-foreground hover:bg-dev-row-hover selected:bg-dev-row-selected"
            renderItem={(row) => (
              <View
                class="min-h-7 min-w-0 flex-1 flex-row items-center gap-1.5"
                style={{ paddingLeft: row.depth * 13 + 4 }}
              >
                <Icon name={row.folder ? "folder" : "file"} color={token("dev-muted")} size={12} />
                <Text testID={`wiki-label-${row.id}`} class="line-clamp-1 text-[12px] text-dev-foreground">{row.label}</Text>
              </View>
            )}
            onSelectedChange={({ selected: id }) => {
              const slug = entryFromTreeId(id);
              if (locked()) return;
              if (slug && (draft()?.fresh || draft()?.slug !== slug)) { props.onChoose(); void load(slug); }
              selected.set(id);
            }}
            onAction={({ id }) => {
              const slug = entryFromTreeId(id);
              if (slug && (draft()?.fresh || draft()?.slug !== slug) && !loading()) void load(slug);
            }}
            empty={<Text class="p-1 text-[11px] text-dev-muted">No entries yet</Text>}
          />
        )}
        </View>
      </View>
    ),
  };

  const outline = computed(() => {
    const value = draft();
    if (!value) return [];
    return markdownSections(TextView.parse(value.mode === "raw" ? value.raw : value.markdown, { html: false }))
      .flatMap(({ heading }) => heading ? [heading] : []);
  });
  const inspector = {
    available: hasDraft,
    label: () => "Wiki inspector",
    header: () => <Text class="text-[13px] font-semibold text-dev-foreground">Page details</Text>,
    render: () => (
      <Scroll class="min-h-0 flex-1" contentClass="gap-4 px-3 pb-4">
        <View class="gap-2">
          <Text class={labelClass}>Properties</Text>
          <Text class="font-mono text-xs text-dev-muted">{draft()?.slug || "New entry"}</Text>
          {mode() === "rich" && <View class="flex-row items-center gap-2">
            <Text class="text-xs text-dev-caption">Tags</Text>
            <Input accessibilityLabel="Wiki tags" placeholder="Comma-separated tags" class={fieldClass}
              disabled={!editing()} value={draft()?.tags ?? ""} onChange={({ value }) => update({ tags: value })} />
          </View>}
        </View>
        {outline().length > 0 && <View class="gap-1">
          <Text class={labelClass}>On this page</Text>
          {outline().map(({ title, level }, index) => (
            <View style={{ paddingLeft: (level - 1) * 8 }}>
              {mode() === "rich" ? (
                <Button variant="ghost" size="xs" class="justify-start" accessibilityLabel={`Go to ${title}`}
                  onPress={() => focusWikiRichEditor?.(index)}>
                  <Text class="line-clamp-1 text-xs text-dev-body">{title}</Text>
                </Button>
              ) : <Text class="text-xs text-dev-body">{title}</Text>}
            </View>
          ))}
        </View>}
        <View class="items-start gap-1">
          <Text class={labelClass}>Backlinks</Text>
          {draft()?.base?.backlinks.length
            ? draft()!.base!.backlinks.map((entry) => <WikiButton label={entry.title} onPress={() => { void load(entry.slug); }} disabled={locked()} />)
            : <Text class="text-xs text-dev-muted">No incoming links</Text>}
        </View>
      </Scroll>
    ),
  };
  return { sidebar, inspector, render: () => (
    <View class="min-h-0 min-w-0 flex-1 bg-dev-canvas">
      <View
        class="min-h-0 min-w-0 flex-1 border border-transparent"
        style={paneBorderStyle("wiki-body")}
      >
        <View
          ref={(node) => { bodyContainerRef = node; }}
          focusable
          onFocusIn={() => setActivePane("wiki-body")}
          class="min-h-0 min-w-0 flex-1 gap-2 p-4"
        >
        {!hasDraft() && <Text class="text-[13px] text-dev-muted">{loading() ? "Opening Wiki entry…" : "Choose an entry or create a new one."}</Text>}
        {hasDraft() && (
          <>
            <View class="shrink-0 flex-row flex-wrap items-center gap-1.5">
              <View class="min-w-20 flex-1">
                <Text class="line-clamp-1 font-mono text-[11px] text-dev-muted">{draft()!.slug.split("/").join("  /  ") || "New entry"}</Text>
              </View>
              <WikiButton
                label={draft()!.mode === "rich" ? "Raw Markdown" : "Rich Editor"}
                onPress={() => { void toggleMode(); }}
                disabled={!editing()}
              />
              <WikiButton
                label="History"
                onPress={() => { void openHistory(draft()!.slug); }}
                disabled={!editing() || draft()!.fresh}
              />
              <Text class="text-[11px] text-dev-caption" accessibilityLiveRegion="polite">
                {locked() ? "Working…" : dirty() ? "Unsaved" : draft()!.base ? "Saved" : "Draft"}
              </Text>
              <Menu align="end" trigger={<View role="button" accessibilityLabel="Wiki page actions"
                class="h-7 w-7 items-center justify-center rounded-md hover:bg-dev-row-hover">
                <Icon name="more" size={15} />
              </View>}>
                <MenuItem disabled={!editing() || !dirty()} onSelect={() => save()}>
                  <Text class="text-xs text-dev-body">Save now</Text>
                </MenuItem>
                {draft()!.base && <MenuItem disabled={!editing()} onSelect={() => confirming.set({ kind: "delete", slug: draft()!.slug })}>
                  <Text class="text-xs text-dev-negative">Delete</Text>
                </MenuItem>}
              </Menu>
            </View>
            <View class="shrink-0 gap-1.5">
              {fresh() && (
                <View class="flex-row items-center gap-2">
                  <Input accessibilityLabel="Wiki folder" placeholder="Folder (optional)" class={fieldClass}
                    disabled={!editing() || draft()!.manualSlug} autoCorrect={false} value={draft()!.folder ?? ""}
                    onChange={({ value }) => update({ folder: value })} />
                  <Text class={`${labelClass} w-9`}>Slug</Text>
                  <Input accessibilityLabel="Wiki slug" placeholder="folder/entry-name" class={fieldClass}
                    disabled={!editing()} autoCorrect={false} value={draft()!.slug} onChange={({ value }) => update({ slug: value, manualSlug: true })} />
                  {draft()!.manualSlug && <WikiButton label="Use title" disabled={!editing()}
                    onPress={() => update({ manualSlug: false })} />}
                </View>
              )}
              {mode() === "rich" && (
                <View class="flex-row items-center gap-2">
                  <Input autoFocus={fresh()} accessibilityLabel="Wiki title" placeholder="Untitled" class="h-10 min-w-0 flex-1 text-xl font-semibold text-dev-foreground placeholder:text-dev-muted"
                      disabled={!editing()} value={draft()!.title} onChange={({ value }) => update({ title: value })} />
                </View>
              )}
            </View>
            <View class="min-h-0 flex-1 overflow-hidden rounded-lg border border-dev-divider bg-dev-canvas">
              {(() => {
                const snapshot = seed();
                if (!snapshot) return null;
                if (snapshot.mode === "raw") return (
                  <Editor ref={(node) => { rawEditor = node; }} value={snapshot.raw}
                    class="min-h-0 flex-1" language="markdown" accessibilityLabel="Wiki raw Markdown"
                    fontSize={scaleFont(13)}
                    readOnly={!editing()} softWrap lineNumbers
                    onChange={({ value }) => {
                      if (value !== draft()?.raw) update({ raw: value });
                    }} />
                );
                return (
                  <RichMarkdownEditor markdown={snapshot.markdown} entries={entries()}
                    label="Wiki rich editor" placeholder="Write your notes…" imagePrefix={wikiAssetPrefix(draft()?.slug ?? "")}
                    loadImage={(name) => WikiHost.image(name)} putImage={(data) => WikiHost.putImage(data)}
                    editable={editing()} onChange={(markdown) => update({ markdown })} onPastePending={pasting.set} onError={error.set}
                    onFocusReady={(fn) => { focusWikiRichEditor = fn; }} />
                );
              })()}
            </View>
          </>
        )}
        {error() && <Text role="alert" class="shrink-0 text-[12px] text-dev-negative">{error()}</Text>}
        {notice() && notice() !== "Saved" && <Text accessibilityLiveRegion="polite" class="shrink-0 text-[11px] text-dev-muted">{notice()}</Text>}
        </View>
      </View>

      {props.visible !== false && versions() && !conflict() && !confirming() && (
        <Dialog accessibilityLabel="Wiki history" class="absolute inset-0 items-center justify-center"
          backdropClass="bg-[#00000099]" onOpenChange={({ open }) => { if (!open) closeHistory(); }}>
          <View class={`${dialogClass} h-[520px] max-h-[86%]`}>
            <View class="flex-row items-center justify-between">
              <Text class="text-[15px] font-semibold text-dev-foreground">History</Text>
              <WikiButton label="Close" onPress={closeHistory} />
            </View>
            <View class="min-h-0 flex-1 flex-row gap-3">
              <Scroll class="w-[260px] shrink-0" contentClass="gap-2">
                {versions()!.map((version) => (
                  <View class="gap-1 rounded-md border border-dev-divider p-2">
                    <WikiButton label={`${version.change} · ${version.commitOid.slice(0, 8)}`}
                      selected={diff()?.version.commitOid === version.commitOid}
                      onPress={() => { const slug = draft()?.slug; if (slug) void showDiff(slug, version); }} />
                    <Text class="text-[11px] text-dev-muted">
                      {[version.provider || version.authorKind, new Date(version.committedAtMs).toLocaleString()].join(" · ")}
                    </Text>
                    {version.conversationId && <Text class="line-clamp-1 font-mono text-[10px] text-dev-muted">{version.conversationId}</Text>}
                  </View>
                ))}
                {!versions()!.length && <Text class="text-[12px] text-dev-muted">No versions yet</Text>}
              </Scroll>
              {diff() && (
                <View class="min-h-0 min-w-0 flex-1 gap-2">
                  <DiffView class="min-h-0 flex-1" language="markdown" softWrap fontSize={scaleFont(12)}
                    oldValue={diff()!.change.oldSource} newValue={diff()!.change.newSource} />
                  <View class="shrink-0 flex-row gap-1.5">
                    <WikiButton label="Restore Version" onPress={() => {
                      const { version, change } = diff()!;
                      confirming.set({ kind: "revert", slug: draft()!.slug, oid: version.commitOid, undo: false, source: change.newSource });
                    }} />
                    <WikiButton label="Undo Change" onPress={() => {
                      const { version, change } = diff()!;
                      confirming.set({ kind: "revert", slug: draft()!.slug, oid: version.commitOid, undo: true, source: change.oldSource });
                    }} />
                  </View>
                </View>
              )}
            </View>
          </View>
        </Dialog>
      )}

      {props.visible !== false && confirming() && !conflict() && (
        <Dialog accessibilityLabel="Confirm Wiki change" class="absolute inset-0 items-center justify-center"
          backdropClass="bg-[#00000099]" onOpenChange={({ open }) => { if (!open && !locked()) confirming.set(undefined); }}>
          <View class={`${dialogClass} max-w-[420px]`}>
            <Text class="text-[15px] font-semibold text-dev-foreground">
              {confirming()!.kind === "delete" ? "Delete Wiki entry?" : "Apply this history change?"}
            </Text>
            <Text class="text-[12px] text-dev-muted">This creates a new Git commit. Earlier versions stay in History.</Text>
            {dirty() && <Text class="text-[12px] text-dev-foreground">This replaces your unsaved draft.</Text>}
            {error() && <Text role="alert" class="text-[12px] text-dev-negative">{error()}</Text>}
            <View class="flex-row justify-end gap-2">
              <WikiButton label="Cancel" onPress={() => confirming.set(undefined)} disabled={locked()} />
              <WikiButton label={confirming()!.kind === "delete" ? "Delete" : "Apply"} disabled={locked()}
                onPress={() => { const mutation = confirming()!; void perform(() => mutate(mutation, draft()?.base?.contentSha256 ?? "")); }} />
            </View>
          </View>
        </Dialog>
      )}

      {props.visible !== false && conflict() && (
        <Dialog accessibilityLabel="Wiki save conflict" class="absolute inset-0 items-center justify-center"
          backdropClass="bg-[#00000099]" onOpenChange={({ open }) => {
            if (!open && !locked()) { conflict.set(undefined); compare.set(false); }
          }}>
          <View class={`${dialogClass} ${compare() ? "h-[480px] max-h-[86%]" : "max-w-[500px]"}`}>
            <Text class="text-[15px] font-semibold text-dev-foreground">Wiki entry changed on disk</Text>
            <Text class="text-[12px] text-dev-muted">{conflict()!.current ? "Compare the disk version with your proposed change." : "The entry was removed on disk."}</Text>
            {compare() && (
              <DiffView class="min-h-0 flex-1" language="markdown" softWrap fontSize={scaleFont(12)}
                oldValue={conflict()!.current?.source ?? ""}
                newValue={conflict()!.mutation.kind === "delete" ? "" : (conflict()!.mutation as Exclude<Mutation, { kind: "delete" }>).source} />
            )}
            {error() && <Text role="alert" class="text-[12px] text-dev-negative">{error()}</Text>}
            <View class="flex-row justify-end gap-2">
              <WikiButton label={compare() ? "Hide Comparison" : "Compare"} disabled={locked()} onPress={() => compare.update((value) => !value)} />
              <WikiButton label="Reload" disabled={locked()} onPress={() => {
                const value = draft();
                if (value) props.drafts.delete(keyFor(value));
                const slug = conflict()!.mutation.slug;
                confirming.set(undefined);
                compare.set(false);
                void load(slug);
              }} />
              <WikiButton label={conflict()!.mutation.kind === "save" ? "Force Save" : conflict()!.mutation.kind === "delete" ? "Force Delete" : "Apply Anyway"}
                disabled={busy() || (conflict()!.mutation.kind === "delete" && !conflict()!.current)}
                onPress={() => {
                  const stale = conflict()!;
                  void perform(() => mutate(stale.mutation, stale.current?.contentSha256 ?? ""));
                }} />
            </View>
          </View>
        </Dialog>
      )}
    </View>
  ) };
}
