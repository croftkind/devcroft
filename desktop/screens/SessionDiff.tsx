import {
  token,
  Scroll,
  View,
  batch,
  cleanup,
  computed,
  effect,
  signal,
  untracked,
  windowSize,
  type InputRef,
  type ScrollRef,
  type ViewRef,
} from "nsh";
import { buildFileTree, FileTree } from "./FileTree";
import { Input, Text, scaleLineHeight, scaleFont } from "./fontScale";
import { TitleBar, DiffView, type DiffLineRange, type DiffViewRef } from "nsh/base";
import { Button, Menu, MenuItem, Tabs, Tab, ToolbarButton } from "../ui";
import { WorkspaceHost, type AttemptDto, type RepoDiffDto, type SessionDto } from "devcroft/native";
import { formatBranchRef, extractHunkPatch, parseUnifiedPatch, type ParsedDiffFile } from "./hostUtils";
import { Icon, IconButton, type SidebarSlot } from "./workspaceUI";
import { ExternalEditorButton } from "./ExternalEditorButton";
import { focusPane, paneBorderStyle, registerPane } from "./navigation/paneRegistry";
import { setActivePane } from "./navigation/navigationStore";
import { createDiffVisualController } from "./navigation/vimDiff";
import { createPrDiffLineMap } from "./prDiffLines";

export type DiffModeOption = {
  id: "against_base" | "uncommitted" | "attempt_checkpoint";
  label: string;
};

const diffModes: readonly DiffModeOption[] = [
  { id: "against_base", label: "Against base" },
  { id: "uncommitted", label: "Uncommitted" },
];

function DiffCounts(props: { additions: number; deletions: number; size?: "sm" | "md" }) {
  const textClass = () => props.size === "md" ? "font-mono text-(length:--text-meta) font-medium" : "font-mono text-(length:--text-meta)";
  return (
    <View class="shrink-0 flex-row items-center gap-1">
      {props.additions > 0 && <Text class={`${textClass()} text-dev-positive`}>+{props.additions}</Text>}
      {props.deletions > 0 && <Text class={`${textClass()} text-dev-negative`}>-{props.deletions}</Text>}
    </View>
  );
}

export function createSessionDiff(props: {
  onClose: () => void;
  onChatStart: () => void;
  onEditor: () => void;
  onToggleChat: () => void;
  onToggleSidebar: () => void;
  onSearch: () => void;
  chatOpen: boolean;
  provisional: boolean;
  workspaceId: string;
  session: SessionDto;
  attempts: AttemptDto[];
  initialRepoId?: string;
  initialMode?: DiffModeOption["id"];
  initialAttemptId?: string;
  refreshToken: number;
  onReferenceInChat: (token: string) => void;
  sidebarOpen: boolean;
}) {
  const mode = signal<DiffModeOption["id"]>(props.initialMode ?? "against_base");
  const selectedAttemptId = signal<string>(props.initialAttemptId ?? "");
  const repoDiffs = signal<RepoDiffDto[]>([]);
  const loading = signal(false);
  const error = signal("");
  const selectedFileId = signal<string | undefined>();
  const collapsedNodes = signal(new Set<string>());
  const selectedLines = signal<DiffLineRange | null>(null);
  const reverting = signal(false);
  const confirmRevertFile = signal(false);

  const orderedAttempts = computed(() => {
    const list = [...props.attempts].reverse();
    const initialId = props.initialAttemptId;
    if (initialId && !list.some((att) => att.attemptId === initialId)) {
      list.unshift({
        attemptId: initialId,
        requestId: "",
        attemptNo: 1,
        status: "completed",
        cwd: "",
        lockedRepos: [],
        processPid: 0,
        processStartMs: 0,
        nativeConversationId: "",
        nativeTurnId: "",
        summary: "Child checkpoint",
        errorMessage: "",
        createdAtMs: 0,
        acknowledgedAtMs: 0,
        completedAtMs: 0,
      });
    }
    return list;
  });

  effect(() => {
    batch(() => {
      mode.set(props.initialMode ?? "against_base");
      selectedAttemptId.set(props.initialAttemptId ?? "");
    });
  });

  effect(() => {
    const list = orderedAttempts();
    if (!selectedAttemptId() && list.length > 0) {
      selectedAttemptId.set(list[0].attemptId);
    }
  });

  let diffRequestGen = 0;
  let disposed = false;
  cleanup(() => {
    disposed = true;
    diffRequestGen += 1;
  });

  const loadDiff = async () => {
    const gen = ++diffRequestGen;
    const currentMode = mode();
    const attemptId = currentMode === "attempt_checkpoint" ? selectedAttemptId() : "";
    if (currentMode === "attempt_checkpoint" && !attemptId) {
      repoDiffs.set([]);
      error.set("");
      loading.set(false);
      return;
    }
    loading.set(true);
    error.set("");
    try {
      const res = await WorkspaceHost.getSessionDiff({
        workspaceId: props.workspaceId,
        sessionId: props.session.summary.sessionId,
        mode: currentMode,
        attemptId,
        workspaceRepoId: "",
      }
      );
      if (disposed || gen !== diffRequestGen) return;
      const initialRepo = props.initialRepoId;
      const repos = res.repos;
      if (initialRepo && repos[0]?.workspaceRepoId !== initialRepo) {
        const first = repos.find((repo) => repo.workspaceRepoId === initialRepo);
        repoDiffs.set(first ? [first, ...repos.filter((repo) => repo !== first)] : repos);
      } else {
        repoDiffs.set(repos);
      }
    } catch (err) {
      if (disposed || gen !== diffRequestGen) return;
      error.set(err instanceof Error ? err.message : String(err));
      repoDiffs.set([]);
    } finally {
      if (!disposed && gen === diffRequestGen) {
        loading.set(false);
      }
    }
  };

  effect(() => {
    props.workspaceId;
    props.session.summary.sessionId;
    props.refreshToken;
    const currentMode = mode();
    if (currentMode === "attempt_checkpoint") {
      selectedAttemptId();
    }
    void loadDiff();
  });

  const folded = signal(new Set<string>());
  const filter = signal("");
  const repoEntries = computed(() =>
    repoDiffs().map((rd) => {
      const files = parseUnifiedPatch(rd);
      return {
        repoDiff: rd,
        files,
        additions: rd.linesAdded,
        deletions: rd.linesDeleted,
      };
    }),
  );

  effect(() => {
    mode();
    selectedAttemptId();
    batch(() => {
      folded.set(new Set());
      filter.set("");
    });
  });
  const visibleEntries = computed(() => {
    const query = filter().trim().toLowerCase();
    return repoEntries().map((entry) => {
      const files = entry.files.filter((file) => (file.repo + "/" + file.path).toLowerCase().includes(query));
      return {
        ...entry,
        files,
        tree: buildFileTree(files, file => file.path, undefined, true),
        additions: query ? files.reduce((sum, file) => sum + file.additions, 0) : entry.additions,
        deletions: query ? files.reduce((sum, file) => sum + file.deletions, 0) : entry.deletions,
      };
    }).filter((entry) => entry.files.length);
  });
  const allFiles = computed(() => visibleEntries().flatMap((entry) => entry.files));
  const totalAdditions = computed(() => visibleEntries().reduce((sum, entry) => sum + entry.additions, 0));
  const totalDeletions = computed(() => visibleEntries().reduce((sum, entry) => sum + entry.deletions, 0));

  const hasFiles = computed(() => allFiles().length > 0);
  const showLoading = computed(() => loading() && !hasFiles());
  const activeFile = computed(() => allFiles().find((f) => f.id === selectedFileId()) ?? allFiles()[0]);
  const activeRepoDiff = computed(() => {
    const repoId = activeFile()?.workspaceRepoId;
    return repoDiffs().find((r) => r.workspaceRepoId === repoId) ?? repoDiffs()[0];
  });
  const activeSessionRepo = computed(() => {
    const repoId = activeFile()?.workspaceRepoId;
    return props.session.repos.find((r) => r.workspaceRepoId === repoId) ?? props.session.repos[0];
  });
  const activeBaseLabel = computed(() =>
    formatBranchRef(activeRepoDiff()?.baseRef || activeSessionRepo()?.diffBaseRef || activeSessionRepo()?.baseRef || ""),
  );
  const activeBranchLabel = computed(() =>
    activeRepoDiff()?.branchName || activeSessionRepo()?.branchName || "",
  );
  const locked = (file: ParsedDiffFile) => !!props.session.repos.find((repo) => repo.workspaceRepoId === file.workspaceRepoId)?.writeLockAttemptId;
  const isWriteLocked = computed(() => !!activeSessionRepo()?.writeLockAttemptId);
  const canRevertUncommitted = computed(
    () => !loading() && mode() === "uncommitted" && props.session.summary.cleanupPhase === "active",
  );

  effect(() => {
    // Reset pending file revert confirmation whenever active file or mode changes.
    activeFile()?.id;
    mode();
    confirmRevertFile.set(false);
  });

  const discardActiveFile = async () => {
    const file = activeFile();
    if (!file || reverting() || isWriteLocked() || !canRevertUncommitted()) return;
    reverting.set(true);
    error.set("");
    try {
      await WorkspaceHost.discardSessionChanges({
        workspaceId: props.workspaceId,
        sessionId: props.session.summary.sessionId,
        workspaceRepoId: file.workspaceRepoId,
        filePath: file.path,
        oldPath: file.oldPath ?? "",
        hunkPatch: "",
      }
      );
      confirmRevertFile.set(false);
      await loadDiff();
    } catch (err) {
      error.set(String(err));
    } finally {
      reverting.set(false);
    }
  };

  const discardHunk = async (file: ParsedDiffFile, hunkIndex: number, oldStart?: number, newStart?: number) => {
    if (reverting() || locked(file) || !canRevertUncommitted()) return;
    const hunkPatch = extractHunkPatch(file.patch, hunkIndex, oldStart, newStart);
    if (!hunkPatch) {
      error.set("Could not extract hunk patch to revert.");
      return;
    }
    reverting.set(true);
    error.set("");
    try {
      await WorkspaceHost.discardSessionChanges({
        workspaceId: props.workspaceId,
        sessionId: props.session.summary.sessionId,
        workspaceRepoId: file.workspaceRepoId,
        filePath: file.path,
        oldPath: file.oldPath ?? "",
        hunkPatch,
      }
      );
      await loadDiff();
    } catch (err) {
      error.set(String(err));
    } finally {
      reverting.set(false);
    }
  };

  const toggleNode = (key: string) =>
    collapsedNodes.update((prev) => {
      const next = new Set(prev);
      if (!next.delete(key)) next.add(key);
      return next;
    });

  const activeLineMap = computed(() => createPrDiffLineMap(activeFile()?.patch ?? ""));
  const selectedFileLines = computed(() => {
    const range = selectedLines();
    return range ? activeLineMap().toFileRange(range) : undefined;
  });

  const referenceDiffRange = (range: DiffLineRange | null) => {
    const file = activeFile();
    if (!file) return;
    const fileRange = range ? activeLineMap().toFileRange(range) : undefined;
    const lineRef = fileRange
      ? fileRange.startLine === fileRange.endLine
        ? `:L${fileRange.startLine}`
        : `:L${fileRange.startLine}-L${fileRange.endLine}`
      : range
        ? range.start === range.end
          ? `:L${range.start + 1}`
          : `:L${range.start + 1}-L${range.end + 1}`
        : "";
    props.onReferenceInChat(`@${file.repo}/${file.path}${lineRef} `);
  };

  const referenceActiveDiff = () => referenceDiffRange(selectedLines());

  let diffFilesContainerRef: ViewRef | undefined;
  let diffBodyContainerRef: ViewRef | undefined;
  const cards = new Map<string, ViewRef>();
  const viewers = new Map<string, DiffViewRef>();
  const currentViewer = () => {
    const id = activeFile()?.id;
    return id && !folded().has(id) ? viewers.get(id) : undefined;
  };
  const allFolded = () => allFiles().every((file) => folded().has(file.id));
  let scroll: ScrollRef | undefined;
  const activate = (file: ParsedDiffFile) => {
    if (file.id !== activeFile()?.id) {
      diffVisual.clear();
      selectedFileId.set(file.id);
      selectedLines.set(null);
    }
  };
  const selectFile = (file: ParsedDiffFile) => {
    activate(file);
    if (folded().has(file.id)) {
      const next = new Set(folded());
      next.delete(file.id);
      folded.set(next);
    }
    cards.get(file.id)?.reveal({ animated: false });
  };
  let diffScrollY = 0;

  const diffVisual = createDiffVisualController({
    paneId: "diff-body",
    getDiffRef: currentViewer,
    getPatch: () => activeFile()?.patch ?? "",
    onSelectionChange: (range) => selectedLines.set(range),
  });

  cleanup(() => diffVisual.dispose());

  effect(() => {
    activeFile()?.id;
    mode();
    untracked(() => diffVisual.clear());
  });

  const stepDiffFile = (delta: number) => {
    const files = allFiles();
    if (!files.length) return;
    const curId = activeFile()?.id ?? "";
    const idx = Math.max(0, files.findIndex((f) => f.id === curId));
    const next = files[Math.max(0, Math.min(files.length - 1, idx + delta))];
    if (next) selectFile(next);
  };

  const jumpHunk = async (forward: boolean) => {
    const viewer = currentViewer();
    if (!viewer || !scroll) return;
    const index = await (forward ? viewer.nextHunk() : viewer.previousHunk());
    if (index === null || viewer !== currentViewer()) return;
    const [hunks, position, viewport, offset] = await Promise.all([
      viewer.hunkBounds(), viewer.node.measure(), scroll.measure(), viewer.scrollOffset(),
    ]);
    const hunk = hunks.find((item) => item.index === index);
    if (viewer !== currentViewer() || !hunk || !position || !viewport) return;
    const top = diffScrollY + position.pagePosition.y - viewport.pagePosition.y;
    scroll.scrollTo({ y: Math.max(0, top + hunk.bounds.origin.y - offset.y - 38), animated: false });
  };

  const scrollDiffBy = (dy: number) => {
    scroll?.scrollTo({ y: Math.max(0, diffScrollY + dy), animated: false });
  };

  let filterInputRef: InputRef | undefined;
  effect(() => {
    const unregFiles = registerPane({
      id: "diff-files",
      isVisible: () => showFileTree(),
      focusTarget: () => diffFilesContainerRef,
      move: (delta) => stepDiffFile(delta),
      top: () => {
        const first = allFiles()[0];
        if (first) selectFile(first);
      },
      bottom: () => {
        const files = allFiles();
        const last = files[files.length - 1];
        if (last) selectFile(last);
      },
      activate: () => {
        focusPane("diff-body");
      },
      focusFilter: () => {
        filterInputRef?.focus();
        return true;
      },
    });
    const unregBody = registerPane({
      id: "diff-body",
      focusTarget: () => diffBodyContainerRef,
      move: (delta) => {
        if (diffVisual.isActive()) {
          diffVisual.move(delta);
        } else {
          scrollDiffBy(delta * 66);
        }
      },
      halfPage: (direction) => {
        if (diffVisual.isActive()) {
          diffVisual.move(direction * 8);
        } else {
          scrollDiffBy(direction * 280);
        }
      },
      top: () => {
        if (diffVisual.isActive()) {
          diffVisual.top();
        } else {
          diffScrollY = 0;
          scroll?.scrollTo({ y: 0, animated: false });
        }
      },
      bottom: () => {
        if (diffVisual.isActive()) {
          diffVisual.bottom();
        } else {
          diffScrollY = 1_000_000;
          scroll?.scrollToEnd({ animated: false });
        }
      },
      nextChange: () => { void jumpHunk(true); },
      prevChange: () => { void jumpHunk(false); },
      nextFile: () => stepDiffFile(1),
      prevFile: () => stepDiffFile(-1),
      toggleFold: () => {
        const file = activeFile();
        if (file) toggleCard(file);
      },
      itemShortcutLabels: { v: "Select lines", C: "Reference" },
      canItemAction: { v: () => Boolean(activeFile()?.patch), C: () => Boolean(activeFile()) },
      itemActions: {
        v: () => diffVisual.start(),
        V: () => diffVisual.start(),
        C: referenceActiveDiff,
        c: () => {
          if (diffVisual.isActive()) {
            diffVisual.commit((range) => referenceDiffRange(range));
          } else {
            referenceActiveDiff();
          }
        },
        y: () => diffVisual.yank(),
        escape: () => diffVisual.clear(),
      },
    });
    return () => {
      unregFiles();
      unregBody();
    };
  });

  const optionsOpen = signal(false);
  const showFileTree = () => props.sidebarOpen;

  const renderDiffSidebar = () => (
    <View
      ref={(node) => { diffFilesContainerRef = node; }}
      focusable
      accessibilityLabel="Diff changed files"
      class="min-h-0 flex-1 pt-1.5"
    >
      <View class="mx-2 my-1 h-7 shrink-0 flex-row items-center gap-1 rounded-lg border border-dev-outline bg-dev-card px-2">
        <Icon name="search" size={12} color={token("dev-caption")} />
        <Input ref={(node) => { filterInputRef = node; }} accessibilityLabel="Filter changed files" placeholder="Filter changed files…" value={filter()}
          onChange={({ value }) => filter.set(value)} autoCorrect={false} autoCapitalize="none"
          class="h-full min-w-0 flex-1 text-xs text-dev-body placeholder:text-dev-subtle" />
        {filter() && <IconButton label="Clear file filter" icon="close" iconSize={10} onPress={() => filter.set("")} />}
      </View>
      {mode() === "attempt_checkpoint" && orderedAttempts().length > 0 && (
        <Menu
          align="end"
          offset={4}
          popupWidth={220}
          trigger={
            <View
              role="button"
              accessibilityLabel="Select checkpoint attempt"
              class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-dev-violet/35 bg-dev-violet/10 px-2 hover:bg-dev-violet/20"
            >
              <Text class="font-mono text-(length:--text-meta) text-dev-violet">
                Attempt {selectedAttemptId().slice(0, 8)}
              </Text>
              <Icon name="chevron" size={10} color={token("dev-violet")} />
            </View>
          }
        >
          {orderedAttempts().map((att) => (
            <MenuItem
              accessibilityLabel={`Checkpoint attempt ${att.attemptId}`}
              role="menuitemradio"
              checked={att.attemptId === selectedAttemptId()}
              class="relative pr-6 checked:bg-dev-glass-selected"
              indicatorClass="absolute right-2"
              indicator={<View>{att.attemptId === selectedAttemptId() && <Icon name="check" size={11} color={token("dev-positive")} />}</View>}
              onSelect={() => selectedAttemptId.set(att.attemptId)}
            >
              <Text class="font-mono text-(length:--text-meta) text-dev-body">
                #{att.attemptNo} · {att.attemptId.slice(0, 8)} ({att.status})
              </Text>
            </MenuItem>
          ))}
        </Menu>
      )}

      <View class="h-8 shrink-0 flex-row items-center gap-1 px-2.5">
        <Text class="text-xs font-medium text-dev-muted">Changed files</Text>
        <Text class="font-mono text-(length:--text-meta) text-dev-caption">{loading() ? "…" : allFiles().length}</Text>
        <View class="flex-1" />
        <DiffCounts additions={totalAdditions()} deletions={totalDeletions()} />
        <IconButton label="Search in Files" icon="search" iconSize={11} onPress={props.onSearch} />
        <Button iconOnly embedded accessibilityLabel="Diff options" accessibilityState={{ expanded: optionsOpen() }}
          onPress={() => optionsOpen.update((open) => !open)}
          class="h-6 w-5 items-center justify-center rounded-md hover:bg-dev-glass-hover">
          <Icon name="more" size={13} />
        </Button>
      </View>
      {optionsOpen() && (
        <View class="mx-1.5 mb-1 shrink-0 flex-row items-center rounded-lg border border-dev-outline bg-dev-card p-0.5">
          <Button embedded accessibilityLabel="Checkpoints" class="h-6 flex-1 items-center justify-center rounded-md hover:bg-dev-glass-hover"
            onPress={() => batch(() => { optionsOpen.set(false); mode.set("attempt_checkpoint"); selectedLines.set(null); })}>
            <Text class="text-xs text-dev-body">Checkpoints</Text>
          </Button>
          <Button embedded accessibilityLabel="Refresh diff" class="h-6 flex-1 items-center justify-center rounded-md hover:bg-dev-glass-hover"
            onPress={() => { optionsOpen.set(false); void loadDiff(); }}>
            <Text class="text-xs text-dev-body">Refresh diff</Text>
          </Button>
        </View>
      )}
      <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-1.5 px-1.5 pb-3">
        {() => visibleEntries().map(({ repoDiff, tree, additions, deletions }) => {
          const repoKey = `repo:${repoDiff.workspaceRepoId}`;
          const open = () => !collapsedNodes().has(repoKey);
          const isActiveRepo = () => activeFile()?.workspaceRepoId === repoDiff.workspaceRepoId;
          return (
            <View class="gap-0.5">
              <Button embedded
                accessibilityLabel={`Diff repository ${repoDiff.repoName}`}
                accessibilityState={{ expanded: open() }}
                onPress={() => toggleNode(repoKey)}
                class={`min-h-6 flex-row items-center gap-1 rounded-md px-1 py-0.5 hover:bg-dev-glass-hover ${isActiveRepo() ? "bg-dev-card" : ""}`}
              >
                <Icon name={open() ? "chevron" : "right"} size={10} color={token("dev-caption")} />
                <Icon name="folder" size={11} color={isActiveRepo() ? token("dev-link") : token("dev-caption")} />
                <View class="min-w-0 flex-1">
                  <Text class={`line-clamp-1 font-mono text-(length:--text-meta) ${isActiveRepo() ? "font-semibold text-dev-foreground" : "font-medium text-dev-secondary"}`}>
                    {repoDiff.repoName}
                  </Text>
                </View>
                <DiffCounts additions={additions} deletions={deletions} />
              </Button>
              {open() && (
                <View class="ml-1.5 gap-0.5 border-l border-dev-divider pl-1.5">
                  <FileTree
                    branch={tree}
                    folderLabel="Diff folder"
                    expansion={{
                      isOpen: path => !collapsedNodes().has(`${repoKey}/${path}`),
                      toggle: path => toggleNode(`${repoKey}/${path}`),
                    }}
                    renderFile={(file) => {
                      const selected = () => activeFile()?.id === file.id;
                      return (
                        <Button embedded
                          accessibilityLabel={`Diff file ${file.name}`}
                          selected={selected()}
                          onPress={() => selectFile(file)}
                          class="h-6 flex-row items-center gap-1 rounded-md px-1 hover:bg-dev-glass-hover selected:bg-dev-glass-selected"
                        >
                          <Icon name="file" size={11} color={selected() ? token("dev-link") : token("dev-caption")} />
                          <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-(length:--text-meta) ${selected() ? "font-medium text-dev-foreground" : "text-dev-muted"}`}>
                            {file.name}
                          </Text>
                          <DiffCounts additions={file.additions} deletions={file.deletions} />
                        </Button>
                      );
                    }}
                  />
                </View>
              )}
            </View>
          );
        })}
      </Scroll>
    </View>
  );

  const compactToolbar = () => windowSize().width < 720;
  const Toolbar = () => (
    <TitleBar accessibilityLabel="Session diff toolbar" class="h-[52px] shrink-0 items-center gap-2 border-b border-dev-divider px-3">
      <View class="min-w-0 flex-1 flex-row items-center gap-1.5 overflow-hidden">
        <ToolbarButton iconOnly accessibilityLabel={props.sidebarOpen ? "Hide sidebar" : "Show sidebar"} selected={props.sidebarOpen} onPress={props.onToggleSidebar}><Icon name="panelLeft" size={14} /></ToolbarButton>
        <Menu align="start" popupWidth={220}
          trigger={<View role="button" accessibilityLabel="Diff repository picker" class="min-w-0 shrink flex-row items-center gap-1 rounded-(--radius) px-1 py-1 hover:bg-dev-glass-hover aria-expanded:bg-dev-glass-selected focus-visible:outline-2 focus-visible:outline-ring">
            <Icon name={isWriteLocked() ? "lock" : "folder"} size={12} color={isWriteLocked() ? token("dev-caution") : token("dev-link")} />
            <Text class="shrink line-clamp-1 font-mono text-xs font-semibold text-dev-body">{activeRepoDiff()?.repoName || "Repositories"}</Text>
            <Icon name="chevron" size={10} />
          </View>}>
          {visibleEntries().map(({ repoDiff, files }) => (
            <MenuItem onSelect={() => selectFile(files[0])}>
              <Text class="text-xs text-dev-body">{repoDiff.repoName}</Text>
            </MenuItem>
          ))}
        </Menu>
        {windowSize().width >= 980 && <Text class="min-w-0 shrink line-clamp-1 font-mono text-(length:--text-meta) text-dev-muted">{activeBaseLabel() || "base"} → {activeBranchLabel() || "HEAD"}</Text>}
        <Button embedded accessibilityLabel="Go to beginning of chat" onPress={props.onChatStart} class="min-w-0 flex-1 flex-row items-center gap-1">
          {isWriteLocked() && <Icon name="lock" size={10} color={token("dev-caution")} />}
          <Text class="shrink line-clamp-1 text-xs text-dev-caution">{props.session.summary.title}</Text>
        </Button>
      </View>
      <Tabs variant="navigation" accessibilityLabel="Diff mode">
        {diffModes.map((option) => (
          <Tab variant="navigation"
            accessibilityLabel={option.label}
            selected={mode() === option.id}
            onPress={() => batch(() => { mode.set(option.id); selectedLines.set(null); })}
            class="h-6 px-2"
          >
            <Text class={`text-xs ${mode() === option.id ? "font-medium text-dev-foreground" : "text-dev-muted"}`}>
              {option.label}
            </Text>
          </Tab>
        ))}
      </Tabs>
      <View class="min-w-0 flex-1 flex-row items-center justify-end gap-1.5">
        <ToolbarButton iconOnly accessibilityLabel="Editor" onPress={props.onEditor}><Icon name="code" size={14} /></ToolbarButton>
        {windowSize().width >= 840 && <ExternalEditorButton workspaceId={props.workspaceId} targetRel={activeSessionRepo()?.canonicalRelPath || props.session.sessionRelPath} />}
        <ToolbarButton iconOnly={compactToolbar()} accessibilityLabel="Toggle session inspector" selected={props.chatOpen} onPress={props.onToggleChat}>
          <Icon name="panelRight" size={12} />
          {!compactToolbar() && <Text class="text-xs text-dev-body">Chat</Text>}
        </ToolbarButton>
        <ToolbarButton iconOnly={compactToolbar()} accessibilityLabel="Close session tools" onPress={props.onClose}>
          {!compactToolbar() && <Text class="font-mono text-(length:--text-meta) text-dev-muted">Esc</Text>}
          <Icon name="close" size={11} />
        </ToolbarButton>
      </View>
    </TitleBar>
  );

  function toggleCard(file: ParsedDiffFile) {
    activate(file);
    diffVisual.clear();
    const next = new Set(folded());
    if (!next.delete(file.id)) next.add(file.id);
    folded.set(next);
  }

  function FileCard(props: { file: ParsedDiffFile }) {
    const id = untracked(() => props.file.id);
    const active = () => id === activeFile()?.id;
    const expanded = () => !folded().has(id);
    const contentHeight = signal(120);
    cleanup(() => {
      cards.delete(id);
      viewers.delete(id);
    });
    return (
      <View class="shrink-0 overflow-hidden rounded-xl border bg-dev-canvas"
        style={{ borderColor: active() ? token("dev-outline") : token("dev-divider") }}>
        <View class="h-[38px] shrink-0 flex-row items-center gap-2 bg-dev-panel px-3"
          ref={(node) => { cards.set(id, node); }}>
          <Button embedded accessibilityLabel={`${expanded() ? "Collapse" : "Expand"} diff ${props.file.path}`}
            onPress={() => toggleCard(props.file)} class="min-w-0 flex-1 flex-row items-center gap-1.5">
            <Icon name={expanded() ? "chevron" : "right"} size={11} />
            <Text class="min-w-0 shrink line-clamp-1 font-mono text-(length:--text-meta) text-dev-muted">{props.file.repo} / {props.file.path.slice(0, -props.file.name.length)}</Text>
            <Text class="min-w-0 shrink line-clamp-1 font-mono text-(length:--text-meta) font-medium text-dev-foreground">{props.file.name}</Text>
            <DiffCounts additions={props.file.additions} deletions={props.file.deletions} size="md" />
          </Button>
          {active() && selectedLines() && (
            <Text class="shrink-0 text-(length:--text-meta) text-dev-caption">
              {selectedFileLines()
                ? selectedFileLines()!.startLine === selectedFileLines()!.endLine
                  ? `Line ${selectedFileLines()!.startLine} selected`
                  : `Lines ${selectedFileLines()!.startLine}–${selectedFileLines()!.endLine} selected`
                : selectedLines()
                  ? selectedLines()!.start === selectedLines()!.end
                    ? `Line ${selectedLines()!.start + 1} selected`
                    : `Lines ${selectedLines()!.start + 1}–${selectedLines()!.end + 1} selected`
                  : ""}
            </Text>
          )}
          {canRevertUncommitted() && (
            active() && confirmRevertFile() ? (
              <View class="shrink-0 flex-row items-center gap-1">
                <Button embedded
                  accessibilityLabel="Confirm revert file"
                  disabled={reverting() || locked(props.file)}
                  onPress={discardActiveFile}
                  class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-dev-negative/35 bg-dev-negative/10 px-2 hover:bg-dev-negative/20 disabled:opacity-45"
                >
                  <Text class="text-xs font-medium text-dev-negative">
                    {reverting() ? "Reverting…" : "Confirm revert"}
                  </Text>
                </Button>
                <Button embedded
                  accessibilityLabel="Cancel revert file"
                  disabled={reverting()}
                  onPress={() => confirmRevertFile.set(false)}
                  class="h-6 shrink-0 items-center justify-center rounded-md border border-dev-outline bg-dev-card px-2 hover:bg-dev-glass-hover"
                >
                  <Text class="text-xs text-dev-muted">Cancel</Text>
                </Button>
              </View>
            ) : (
              <Button embedded
                accessibilityLabel="Revert file changes"
                disabled={reverting() || locked(props.file)}
                onPress={() => { activate(props.file); confirmRevertFile.set(true); }}
                class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-dev-negative/35 bg-dev-negative/10 px-2 hover:bg-dev-negative/20 disabled:opacity-40"
              >
                <Icon name="refresh" size={10} color={token("dev-negative")} />
                <Text class="text-xs font-medium text-dev-negative">Revert file</Text>
              </Button>
            )
          )}
          <Button embedded accessibilityLabel={`Ask about ${props.file.path}`} onPress={() => {
            activate(props.file);
            referenceActiveDiff();
          }} class="h-6 shrink-0 flex-row items-center gap-1 rounded-md px-1 hover:bg-dev-glass-hover">
            <Icon name="bubble" size={11} color={token("dev-link")} />
            <Text class="text-xs text-dev-link">Ask</Text>
          </Button>
        </View>
        {expanded() && (
          <View accessibilityLabel={`Diff viewer: ${props.file.name}`} class="shrink-0 border-t border-dev-divider">
            <View class="h-[26px] shrink-0 justify-center border-b border-dev-outline bg-dev-card px-3">
              <Text class="line-clamp-1 font-mono text-(length:--text-meta) text-dev-link">{props.file.hunkHeader}</Text>
            </View>
            <DiffView
              ref={(node) => { viewers.set(id, node); }}
              class="w-full shrink-0"
              style={{ height: Math.max(scaleLineHeight(25, 12), Math.min(1600, contentHeight())) }}
              patch={props.file.patch}
              language={props.file.name}
              layout="unified"
              inline="none"
              indicators="classic"
              fontSize={scaleFont(12)}
              lineHeight={scaleLineHeight(25, 12)}
              onScroll={({ contentSize }) => contentHeight.set(Math.ceil(contentSize.height))}
              renderHunkActions={
                canRevertUncommitted() && !locked(props.file)
                  ? (hunk) => (
                    <Button embedded
                      accessibilityLabel={`Revert hunk ${hunk.index + 1}`}
                      disabled={reverting()}
                      onPress={() => discardHunk(props.file, hunk.index, hunk.oldStart, hunk.newStart)}
                      class="h-5 shrink-0 flex-row items-center gap-1 rounded border border-dev-negative/35 bg-dev-negative/10 px-1.5 hover:bg-dev-negative/20 disabled:opacity-40"
                    >
                      <Icon name="refresh" size={9} color={token("dev-negative")} />
                      <Text class="text-(length:--text-meta) font-medium text-dev-negative">Revert hunk</Text>
                    </Button>
                  )
                  : undefined
              }
              classes={{
                separator: "border-y border-dev-outline bg-dev-card font-mono text-(length:--text-meta) text-dev-link",
                side: "bg-dev-canvas",
                gutter: "bg-dev-canvas px-2",
                lineNumber: "text-dev-subtle",
                lineNumberAdded: "text-dev-positive",
                lineNumberDeleted: "text-dev-negative",
                content: "bg-dev-canvas px-2",
                lineAdded: "bg-dev-positive/10",
                lineDeleted: "bg-dev-negative/10",
                indicatorAdded: "text-dev-positive",
                indicatorDeleted: "text-dev-negative",
              }}
              onLineSelectionChange={({ range }) => {
                if (range) activate(props.file);
                if (active()) selectedLines.set(range);
              }}
            />
          </View>
        )}
      </View>
    );
  }

  const sidebarSlot: SidebarSlot = {
    pane: () => "diff-files",
    render: renderDiffSidebar,
    surfaceToolbar: Toolbar,
  };

  return { sidebar: sidebarSlot, render: () => (
    <View accessibilityLabel="Session diff" class="relative min-h-0 min-w-0 flex-1 bg-dev-canvas">
        {props.provisional && (
          <Text class="shrink-0 bg-dev-caution/10 px-3 py-2 text-xs text-dev-caution">
            Provisional diff · Background work can still change files in this checkout.
          </Text>
        )}
        <View class="relative min-h-0 flex-1 flex-row">
          <View
            ref={(node) => { diffBodyContainerRef = node; }}
            focusable
            onFocusIn={() => setActivePane("diff-body")}
            class="min-h-0 min-w-0 flex-1 border border-transparent bg-dev-canvas"
            style={paneBorderStyle("diff-body")}
          >
            {error() ? (
              <View class="shrink-0 border-b border-dev-negative/35 bg-dev-negative/10 px-3 py-1.5">
                <Text role="alert" class="text-xs text-dev-error-label">{error()}</Text>
              </View>
            ) : null}

            {isWriteLocked() && canRevertUncommitted() ? (
              <View class="shrink-0 flex-row items-center gap-1.5 border-b border-dev-caution/35 bg-dev-caution/10 px-3 py-1.5">
                <Icon name="lock" size={11} color={token("dev-caution")} />
                <Text class="text-xs text-dev-caution">
                  Repository is write-locked by an active agent run — reverting is disabled until it finishes.
                </Text>
              </View>
            ) : null}
            {() => showLoading() ? (
              <View class="min-h-0 flex-1 items-center justify-center">
                <Text class="text-xs text-dev-muted">Computing session diff…</Text>
              </View>
            ) : hasFiles() ? (
              <Scroll ref={(node) => { scroll = node; }} class="min-h-0 flex-1 bg-dev-canvas"
                contentClass="gap-3 px-4 pb-4" onScroll={({ offset }) => { diffScrollY = offset.y; }}>
                <View class="h-10 shrink-0 flex-row items-center gap-2 pt-2">
                  <Text class="shrink line-clamp-1 text-xs font-medium text-dev-body">
                    {mode() === "against_base" ? `Changes against ${activeBaseLabel() || "base"}` : mode() === "uncommitted" ? "Uncommitted changes" : "Checkpoint changes"}
                  </Text>
                  {activeFile()!.baseOid && activeFile()!.headOid && (
                    <Text class="shrink line-clamp-1 font-mono text-(length:--text-meta) text-dev-subtle">{activeFile()!.baseOid.slice(0, 7)} → {activeFile()!.headOid.slice(0, 7)}</Text>
                  )}
                  <View class="flex-1" />
                  <Button accessibilityLabel={allFolded() ? "Expand all" : "Collapse all"} embedded class="min-h-6 rounded-md px-2"
                    onPress={() => {
                      diffVisual.clear();
                      folded.set(new Set(allFolded() ? [] : allFiles().map((file) => file.id)));
                    }}>
                    <Text class="text-xs font-medium text-dev-muted">{allFolded() ? "Expand all" : "Collapse all"}</Text>
                  </Button>
                </View>
                <Each of={allFiles()} key={file => file.id}>
                  {file => <FileCard file={file()} />}
                </Each>
              </Scroll>
            ) : (
              <View class="min-h-0 flex-1 items-center justify-center gap-2 p-6">
                <Icon name="code" size={20} color={token("dev-subtle")} />
                <Text class="text-xs text-dev-muted">
                  {filter().trim() ? "No matching files." : mode() === "against_base" && !props.session.repos.some((repo) => repo.checkoutPhase === "ready")
                    ? "No repositories checked out."
                    : mode() === "attempt_checkpoint"
                    ? "No checkpoint diff recorded for this attempt."
                    : mode() === "uncommitted"
                      ? "No uncommitted changes in this session."
                      : "No modified repositories in this session yet."}
                </Text>
              </View>
            )}
          </View>
      </View>
    </View>
  ) };
}
