import type { JSX } from "nsh";
import { Scroll, View, batch, cleanup, computed, effect, signal, untracked, type ViewRef } from "nsh";
import { Text, scaleFont } from "./fontScale";
import { Button, DiffView, Menu, MenuItem, type DiffLineRange, type DiffViewRef } from "nsh/base";
import {
  HostBridge,
  WorkspaceHost,
  type AttemptDto,
  type RepoDiffDto,
  type SessionDto,
} from "devcroft-next/native";
import { extractHunkPatch, parseUnifiedPatch, type ParsedDiffFile } from "./hostUtils";
import { Icon, type SidebarSlot } from "./workspaceUI";
import { preferredExternalEditor } from "./editorPreference";
import { hintRef, invalidateHintsOnScroll } from "./navigation/hintRegistry";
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
const externalEditors = ["VS Code", "Cursor", "Zed"] as const;

function formatBranchRef(ref: string): string {
  return ref
    .trim()
    .replace(/^refs\/remotes\/origin\//, "")
    .replace(/^origin\//, "")
    .replace(/^refs\/heads\//, "");
}

type TreeFolder = {
  name: string;
  key: string;
  folders: TreeFolder[];
  files: ParsedDiffFile[];
};

function buildFolderTree(repo: string, files: ParsedDiffFile[]): TreeFolder[] {
  const roots: TreeFolder[] = [];
  for (const file of files) {
    let siblings = roots;
    let prefix = repo;
    for (let i = 0; i < file.folders.length; i++) {
      const segment = file.folders[i];
      prefix = `${prefix}/${segment}`;
      let node = siblings.find((entry) => entry.name === segment);
      if (!node) {
        node = { name: segment, key: prefix, folders: [], files: [] };
        siblings.push(node);
      }
      if (i === file.folders.length - 1) {
        node.files.push(file);
      }
      siblings = node.folders;
    }
  }
  return roots;
}

function DiffCounts(props: { additions: number; deletions: number; size?: "sm" | "md" }) {
  const textClass = props.size === "md" ? "font-mono text-[11px] font-medium" : "font-mono text-[10px]";
  return (
    <View class="shrink-0 flex-row items-center gap-1">
      {props.additions > 0 && <Text class={`${textClass} text-[#58dbaa]`}>+{props.additions}</Text>}
      {props.deletions > 0 && <Text class={`${textClass} text-[#ff5364]`}>-{props.deletions}</Text>}
    </View>
  );
}

function FolderBranch(props: {
  node: TreeFolder;
  activeId: string;
  collapsed: ReadonlySet<string>;
  onToggle: (key: string) => void;
  onSelect: (file: ParsedDiffFile) => void;
}) {
  const open = () => !props.collapsed.has(props.node.key);
  return (
    <View class="gap-0.5">
      <View
        role="button"
        accessibilityLabel={`Diff folder ${props.node.name}`}
        accessibilityState={{ expanded: open() }}
        onPress={() => props.onToggle(props.node.key)}
        class="h-6 flex-row items-center gap-1 rounded-md px-1 hover:bg-[#17171e]"
      >
        <Icon name={open() ? "chevron" : "right"} size={10} color="#686876" />
        <Icon name="folder" size={12} color="#767684" />
        <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#8d8d9c]">{props.node.name}</Text>
      </View>
      {open() && (
        <View class="ml-1.5 gap-0.5 border-l border-[#202027] pl-1.5">
          {props.node.folders.map((child) => (
            <FolderBranch
              node={child}
              activeId={props.activeId}
              collapsed={props.collapsed}
              onToggle={props.onToggle}
              onSelect={props.onSelect}
            />
          ))}
          {props.node.files.map((file) => {
            const selected = () => props.activeId === file.id;
            return (
              <Button
                ref={hintRef({
                  id: `session-diff-file:${file.id}`,
                  label: file.path,
                  paneId: "diff-files",
                  priority: 10,
                  onActivate: () => props.onSelect(file),
                  getYankText: () => file.path,
                })}
                accessibilityLabel={`Diff file ${file.name}`}
                selected={selected()}
                onPress={() => props.onSelect(file)}
                class="h-6 flex-row items-center gap-1 rounded-md px-1 hover:bg-[#17171e] selected:bg-[#26262d]"
              >
                <Icon name="file" size={11} color={selected() ? "#7da5f8" : "#6c6c7a"} />
                <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-[11px] ${selected() ? "font-medium text-[#eaedf7]" : "text-dev-muted"}`}>
                  {file.name}
                </Text>
                <DiffCounts additions={file.additions} deletions={file.deletions} />
              </Button>
            );
          })}
        </View>
      )}
    </View>
  );
}

export function SessionDiff(props: {
  workspaceId: string;
  session: SessionDto;
  attempts: AttemptDto[];
  initialRepoId?: string;
  initialMode?: DiffModeOption["id"];
  initialAttemptId?: string;
  refreshToken: number;
  onReferenceInChat: (token: string) => void;
  sidebarOpen: boolean;
  onSidebar?: (slot: SidebarSlot | null, owner?: SidebarSlot) => void;
}) {
  const mode = signal<DiffModeOption["id"]>(props.initialMode ?? "against_base");
  const selectedAttemptId = signal<string>(props.initialAttemptId ?? "");
  const repoDiffs = signal<RepoDiffDto[]>([]);
  const loading = signal(false);
  const error = signal("");
  const selectedFileId = signal<string | undefined>();
  const collapsedNodes = signal(new Set<string>());
  const selectedLines = signal<DiffLineRange | null>(null);
  const externalEditor = signal<string>(preferredExternalEditor().target);
  const editorStatus = signal("");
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
    mode.set(props.initialMode ?? "against_base");
    selectedAttemptId.set(props.initialAttemptId ?? "");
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
      const res = await WorkspaceHost.getSessionDiff(
        props.workspaceId,
        props.session.summary.sessionId,
        currentMode,
        attemptId,
        "",
      );
      if (disposed || gen !== diffRequestGen) return;
      repoDiffs.set(res.repos);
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

  const repoEntries = computed(() =>
    repoDiffs().map((rd) => {
      const files = parseUnifiedPatch(rd);
      return {
        repoDiff: rd,
        files,
        tree: buildFolderTree(rd.repoName, files),
        additions: rd.linesAdded,
        deletions: rd.linesDeleted,
      };
    }),
  );

  const allFiles = computed(() => repoEntries().flatMap((entry) => entry.files));
  const totalAdditions = computed(() => repoEntries().reduce((sum, entry) => sum + entry.additions, 0));
  const totalDeletions = computed(() => repoEntries().reduce((sum, entry) => sum + entry.deletions, 0));

  effect(() => {
    const initialRepo = props.initialRepoId;
    if (initialRepo && !selectedFileId()) {
      const match = allFiles().find((f) => f.workspaceRepoId === initialRepo);
      if (match) selectedFileId.set(match.id);
    }
  });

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
    formatBranchRef(activeRepoDiff()?.baseRef || activeSessionRepo()?.baseRef || ""),
  );
  const activeBranchLabel = computed(() =>
    activeRepoDiff()?.branchName || activeSessionRepo()?.branchName || "",
  );
  const isWriteLocked = computed(() => !!activeSessionRepo()?.writeLockAttemptId);
  const canRevertUncommitted = computed(
    () => mode() === "uncommitted" && props.session.summary.cleanupPhase === "active",
  );

  effect(() => {
    // Reset pending file revert confirmation whenever active file or mode changes.
    activeFile()?.id;
    mode();
    confirmRevertFile.set(false);
  });

  const discardActiveFile = async () => {
    const file = activeFile();
    if (!file || reverting() || isWriteLocked()) return;
    reverting.set(true);
    error.set("");
    try {
      await WorkspaceHost.discardSessionChanges(
        props.workspaceId,
        props.session.summary.sessionId,
        file.workspaceRepoId,
        file.path,
        file.oldPath ?? "",
        "",
      );
      confirmRevertFile.set(false);
      await loadDiff();
    } catch (err) {
      error.set(String(err));
    } finally {
      reverting.set(false);
    }
  };

  const discardHunk = async (hunkIndex: number, oldStart?: number, newStart?: number) => {
    const file = activeFile();
    if (!file || reverting() || isWriteLocked()) return;
    const hunkPatch = extractHunkPatch(file.patch, hunkIndex, oldStart, newStart);
    if (!hunkPatch) {
      error.set("Could not extract hunk patch to revert.");
      return;
    }
    reverting.set(true);
    error.set("");
    try {
      await WorkspaceHost.discardSessionChanges(
        props.workspaceId,
        props.session.summary.sessionId,
        file.workspaceRepoId,
        file.path,
        file.oldPath ?? "",
        hunkPatch,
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
  let diffViewRef: DiffViewRef | undefined;
  let diffScrollY = 0;
  let diffContextExpanded = false;

  const diffVisual = createDiffVisualController({
    paneId: "diff-body",
    getDiffRef: () => diffViewRef,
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
    if (next) {
      diffVisual.clear();
      diffScrollY = 0;
      batch(() => {
        selectedFileId.set(next.id);
        selectedLines.set(null);
      });
    }
  };

  const scrollDiffBy = (dy: number) => {
    const ref = diffViewRef;
    if (!ref) return;
    void ref.scrollOffset().then((off) => {
      const nextY = Math.max(0, off.y + dy);
      diffScrollY = nextY;
      ref.setScrollOffset({ x: 0, y: nextY });
    }).catch(() => {
      const nextY = Math.max(0, diffScrollY + dy);
      diffScrollY = nextY;
      ref.setScrollOffset({ x: 0, y: nextY });
    });
  };

  effect(() => {
    const unregFiles = registerPane({
      id: "diff-files",
      isVisible: () => showFileTree(),
      focusTarget: () => diffFilesContainerRef,
      move: (delta) => stepDiffFile(delta),
      top: () => {
        const first = allFiles()[0];
        if (first) batch(() => { selectedFileId.set(first.id); selectedLines.set(null); });
      },
      bottom: () => {
        const files = allFiles();
        const last = files[files.length - 1];
        if (last) batch(() => { selectedFileId.set(last.id); selectedLines.set(null); });
      },
      activate: () => {
        focusPane("diff-body");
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
          diffViewRef?.setScrollOffset({ x: 0, y: 0 });
        }
      },
      bottom: () => {
        if (diffVisual.isActive()) {
          diffVisual.bottom();
        } else {
          diffScrollY = 1_000_000;
          diffViewRef?.setScrollOffset({ x: 0, y: 1_000_000 });
        }
      },
      nextChange: () => { void diffViewRef?.nextHunk(); },
      prevChange: () => { void diffViewRef?.previousHunk(); },
      nextFile: () => stepDiffFile(1),
      prevFile: () => stepDiffFile(-1),
      toggleFold: () => {
        const ref = diffViewRef;
        if (!ref) return;
        const file = activeFile();
        if (file) {
          try {
            ref.toggleFile(file.path);
          } catch {
            // Single-file patch without collapsible header; toggle context expansion instead
          }
        }
        diffContextExpanded = !diffContextExpanded;
        if (diffContextExpanded) ref.expandAll();
        else ref.collapseAll();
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

  const openExternal = async () => {
    const targetRel = activeSessionRepo()?.canonicalRelPath || props.session.sessionRelPath;
    editorStatus.set("Opening…");
    try {
      await HostBridge.openExternalEditor(externalEditor(), props.workspaceId, targetRel);
      editorStatus.set("Opened");
    } catch (err) {
      editorStatus.set(String(err));
    }
  };

  const ExternalEditorButton = () => (
    <View class="h-6 shrink-0 flex-row items-center overflow-hidden rounded-md border border-[#29292e] bg-[#161619]">
      <Button
        accessibilityLabel={`Open in ${externalEditor()}`}
        onPress={() => void openExternal()}
        class="h-full flex-row items-center gap-1 px-2 hover:bg-[#1e2433]"
      >
        <Icon name="externalLink" size={11} color="#7aa2f7" />
        <Text class="text-[11px] font-medium text-[#dce4f7]">{editorStatus() || externalEditor()}</Text>
      </Button>
      <Menu
        align="end"
        offset={4}
        popupClass="rounded-lg border border-[#303037] bg-[#151518] p-1 shadow-xl"
        popupStyle={{ width: 132 }}
        trigger={
          <View role="button" accessibilityLabel="Choose external editor" class="h-full items-center justify-center border-l border-[#29292e] px-1.5 hover:bg-[#1e2433]">
            <Icon name="chevron" size={10} color="#7f93c2" />
          </View>
        }
      >
        {externalEditors.map((name) => (
          <MenuItem
            accessibilityLabel={name}
            role="menuitemradio"
            checked={externalEditor() === name}
            class="relative h-7 flex-row items-center rounded-md px-2 pr-6 hover:bg-[#202026]"
            indicatorClass="absolute right-2"
            indicator={<View>{externalEditor() === name && <Icon name="check" size={11} color="#62c99d" />}</View>}
            onSelect={() => batch(() => { externalEditor.set(name); editorStatus.set(""); })}
          >
            <Text class="text-[11px] text-dev-body">{name}</Text>
          </MenuItem>
        ))}
      </Menu>
    </View>
  );

  const optionsOpen = signal(false);
  const showFileTree = () => props.sidebarOpen;

  const renderDiffSidebar = () => (
    <View
      ref={(node) => { diffFilesContainerRef = node; }}
      focusable
      accessibilityLabel="Diff changed files"
      class="min-h-0 flex-1 pt-1.5"
    >
              <View class="mx-1.5 shrink-0 flex-row items-center rounded-lg border border-[#292931] bg-[#19191f] p-0.5">
                {diffModes.map((option) => (
                  <Button
                    ref={hintRef({
                      id: `session-diff-mode:${option.id}`,
                      label: option.label,
                      paneId: "diff-files",
                      onActivate: () => batch(() => { mode.set(option.id); selectedLines.set(null); }),
                    })}
                    accessibilityLabel={option.label}
                    selected={mode() === option.id}
                    onPress={() => batch(() => { mode.set(option.id); selectedLines.set(null); })}
                    class="h-6 flex-1 items-center justify-center rounded-md px-2 hover:bg-[#191921] selected:bg-[#323238]"
                  >
                    <Text class={`text-[11px] ${mode() === option.id ? "font-medium text-[#efeff5]" : "text-[#7d7d8c]"}`}>
                      {option.label}
                    </Text>
                  </Button>
                ))}
              </View>

              {mode() === "attempt_checkpoint" && orderedAttempts().length > 0 && (
                <Menu
                  align="end"
                  offset={4}
                  popupClass="rounded-lg border border-[#303037] bg-[#151518] p-1 shadow-xl"
                  popupStyle={{ width: 220 }}
                  trigger={
                    <View
                      role="button"
                      accessibilityLabel="Select checkpoint attempt"
                      class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#3d315c] bg-[#1b1629] px-2 hover:bg-[#241d38]"
                    >
                      <Text class="font-mono text-[10.5px] text-[#cbb6ff]">
                        Attempt {selectedAttemptId().slice(0, 8)}
                      </Text>
                      <Icon name="chevron" size={10} color="#cbb6ff" />
                    </View>
                  }
                >
                  {orderedAttempts().map((att) => (
                    <MenuItem
                      accessibilityLabel={`Checkpoint attempt ${att.attemptId}`}
                      role="menuitemradio"
                      checked={att.attemptId === selectedAttemptId()}
                      class="relative h-7 flex-row items-center gap-2 rounded-md px-2 pr-6 hover:bg-[#202026] checked:bg-[#232329]"
                      indicatorClass="absolute right-2"
                      indicator={<View>{att.attemptId === selectedAttemptId() && <Icon name="check" size={11} color="#62c99d" />}</View>}
                      onSelect={() => selectedAttemptId.set(att.attemptId)}
                    >
                      <Text class="font-mono text-[10.5px] text-dev-body">
                        #{att.attemptNo} · {att.attemptId.slice(0, 8)} ({att.status})
                      </Text>
                    </MenuItem>
                  ))}
                </Menu>
              )}

              <View class="h-8 shrink-0 flex-row items-center gap-1 px-2.5">
                <Text class="text-[10px] uppercase tracking-[0.6px] text-[#777785]">Files Changed</Text>
                <Text class="font-mono text-[10px] text-[#777785]">{loading() ? "…" : allFiles().length}</Text>
                <View class="flex-1" />
                <DiffCounts additions={totalAdditions()} deletions={totalDeletions()} />
                <Button accessibilityLabel="Diff options" accessibilityState={{ expanded: optionsOpen() }}
                  onPress={() => optionsOpen.update((open) => !open)}
                  class="h-6 w-5 items-center justify-center rounded-md hover:bg-[#292931]">
                  <Icon name="more" size={13} />
                </Button>
              </View>
              {optionsOpen() && (
                <View class="mx-1.5 mb-1 shrink-0 flex-row items-center rounded-lg border border-[#292931] bg-[#19191f] p-0.5">
                  <Button accessibilityLabel="Checkpoints" class="h-6 flex-1 items-center justify-center rounded-md hover:bg-[#232329]"
                    onPress={() => batch(() => { optionsOpen.set(false); mode.set("attempt_checkpoint"); selectedLines.set(null); })}>
                    <Text class="text-[11px] text-dev-body">Checkpoints</Text>
                  </Button>
                  <Button accessibilityLabel="Refresh diff" class="h-6 flex-1 items-center justify-center rounded-md hover:bg-[#232329]"
                    onPress={() => { optionsOpen.set(false); void loadDiff(); }}>
                    <Text class="text-[11px] text-dev-body">Refresh diff</Text>
                  </Button>
                </View>
              )}
              <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-1.5 px-1.5 pb-3" onScroll={invalidateHintsOnScroll}>
                {() => repoEntries().map(({ repoDiff, tree, additions, deletions }) => {
                  const repoKey = `repo:${repoDiff.workspaceRepoId}`;
                  const open = () => !collapsedNodes().has(repoKey);
                  const isActiveRepo = () => activeFile()?.workspaceRepoId === repoDiff.workspaceRepoId;
                  const matchingRepo = props.session.repos.find((r) => r.workspaceRepoId === repoDiff.workspaceRepoId);
                  const baseLabel = formatBranchRef(repoDiff.baseRef || matchingRepo?.baseRef || "");
                  const branchLabel = repoDiff.branchName || matchingRepo?.branchName || "";
                  return (
                    <View class="gap-0.5">
                      <View
                        role="button"
                        accessibilityLabel={`Diff repository ${repoDiff.repoName}`}
                        accessibilityState={{ expanded: open() }}
                        onPress={() => toggleNode(repoKey)}
                        class={`min-h-6 flex-row items-center gap-1 rounded-md px-1 py-0.5 hover:bg-[#202027] ${isActiveRepo() ? "bg-[#19191f]" : ""}`}
                      >
                        <Icon name={open() ? "chevron" : "right"} size={10} color="#6d6d7b" />
                        <Icon name="folder" size={11} color={isActiveRepo() ? "#7aa2f7" : "#7c7c8a"} />
                        <View class="min-w-0 flex-1">
                          <Text class={`line-clamp-1 text-[11px] ${isActiveRepo() ? "font-semibold text-[#e6e6ee]" : "font-medium text-[#b8b8c4]"}`}>
                            {repoDiff.repoName}
                          </Text>
                          {mode() === "against_base" && (baseLabel || branchLabel) && (
                            <Text class="line-clamp-1 font-mono text-[9.5px] text-[#7a7a8b]">
                              {baseLabel || "base"} → {branchLabel || "HEAD"}
                            </Text>
                          )}
                        </View>
                        <DiffCounts additions={additions} deletions={deletions} />
                      </View>
                      {open() && (
                        <View class="ml-1.5 gap-0.5 border-l border-[#202027] pl-1.5">
                          {tree.map((folder) => (
                            <FolderBranch
                              node={folder}
                              activeId={activeFile()?.id ?? ""}
                              collapsed={collapsedNodes()}
                              onToggle={toggleNode}
                              onSelect={(f) => batch(() => { selectedFileId.set(f.id); selectedLines.set(null); })}
                            />
                          ))}
                        </View>
                      )}
                    </View>
                  );
                })}
              </Scroll>
    </View>
  );

  const sidebarSlot: SidebarSlot = {
    pane: () => "diff-files",
    render: renderDiffSidebar,
  };
  props.onSidebar?.(sidebarSlot);
  cleanup(() => props.onSidebar?.(null, sidebarSlot));

  return (
    <View accessibilityLabel="Session diff" class="relative min-h-0 min-w-0 flex-1 bg-[#121214]">
        <View class="relative min-h-0 flex-1 flex-row">
          <View
            ref={(node) => { diffBodyContainerRef = node; }}
            focusable
            onFocusIn={() => setActivePane("diff-body")}
            class="min-h-0 min-w-0 flex-1 border border-transparent bg-dev-canvas"
            style={paneBorderStyle("diff-body")}
          >
            {error() ? (
              <View class="shrink-0 border-b border-[#5f3134] bg-[#241315] px-3 py-1.5">
                <Text role="alert" class="text-[11px] text-dev-error-label">{error()}</Text>
              </View>
            ) : null}

            {isWriteLocked() && canRevertUncommitted() ? (
              <View class="shrink-0 flex-row items-center gap-1.5 border-b border-[#533c18] bg-[#241a0d] px-3 py-1.5">
                <Icon name="lock" size={11} color="#eaa735" />
                <Text class="text-[11px] text-[#f1bd57]">
                  Repository is write-locked by an active agent run — reverting is disabled until it finishes.
                </Text>
              </View>
            ) : null}
            {() => loading() && allFiles().length === 0 ? (
              <View class="min-h-0 flex-1 items-center justify-center">
                <Text class="text-xs text-[#8a8a98]">Computing session diff…</Text>
              </View>
            ) : activeFile() ? (
              <>
                <View class="min-h-[36px] shrink-0 flex-row flex-wrap items-center gap-2 border-b border-[#24242a] bg-[#0e0e12] px-3">
                  <View
                    ref={hintRef({
                      id: `session-diff-active-file:${activeFile()!.id}`,
                      label: activeFile()!.path,
                      paneId: "diff-body",
                      priority: 9,
                      getYankText: () => activeFile()!.headOid || activeFile()!.baseOid || activeFile()!.path,
                    })}
                    class="min-w-[100px] flex-1 flex-row items-center gap-1.5"
                  >
                    <Text class="shrink-0 font-mono text-[11px] text-[#6d6d7b]">{activeFile()!.repo}</Text>
                    <Text class="shrink-0 font-mono text-[11px] text-[#4c4c58]">/</Text>
                    <Text class="min-w-0 shrink line-clamp-1 font-mono text-[11px] font-medium text-[#e2e2ea]">
                      {activeFile()!.path}
                    </Text>
                    <DiffCounts additions={activeFile()!.additions} deletions={activeFile()!.deletions} />
                    {mode() === "against_base" && (activeBaseLabel() || activeBranchLabel()) && (
                      <View class="shrink-0 flex-row items-center gap-1 rounded border border-[#262630] bg-[#15151c] px-1.5 py-0.5">
                        <Icon name="branch" size={9} color="#747486" />
                        <Text class="font-mono text-[10px] text-[#9b9bac]">{activeBaseLabel() || "base"}</Text>
                        <Text class="font-mono text-[10px] text-[#5e5e6d]">→</Text>
                        <Text class="font-mono text-[10px] text-[#d5dcf0]">{activeBranchLabel() || "HEAD"}</Text>
                      </View>
                    )}
                  </View>
                  {canRevertUncommitted() && (
                    confirmRevertFile() ? (
                      <View class="shrink-0 flex-row items-center gap-1">
                        <Button
                          accessibilityLabel="Confirm revert file"
                          disabled={reverting() || isWriteLocked()}
                          onPress={discardActiveFile}
                          class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#6e3134] bg-[#361619] px-2 hover:bg-[#491d21] disabled:opacity-45"
                        >
                          <Text class="text-[11px] font-medium text-[#f5a9ad]">
                            {reverting() ? "Reverting…" : "Confirm revert"}
                          </Text>
                        </Button>
                        <Button
                          accessibilityLabel="Cancel revert file"
                          disabled={reverting()}
                          onPress={() => confirmRevertFile.set(false)}
                          class="h-6 shrink-0 items-center justify-center rounded-md border border-dev-outline bg-[#16161c] px-2 hover:bg-[#22222a]"
                        >
                          <Text class="text-[11px] text-[#a0a0ae]">Cancel</Text>
                        </Button>
                      </View>
                    ) : (
                      <Button
                        accessibilityLabel="Revert file changes"
                        disabled={reverting() || isWriteLocked()}
                        onPress={() => confirmRevertFile.set(true)}
                        class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#4a282b] bg-[#201315] px-2 hover:bg-[#2e181b] disabled:opacity-40"
                      >
                        <Icon name="refresh" size={10} color="#e68488" />
                        <Text class="text-[11px] font-medium text-[#efb1b4]">Revert file</Text>
                      </Button>
                    )
                  )}
                  <Button
                    accessibilityLabel="Reference diff in chat"
                    onPress={referenceActiveDiff}
                    class="h-6 shrink-0 flex-row items-center gap-1 rounded-md px-1 hover:bg-[#22222a]"
                  >
                    <Icon name="link" size={11} color="#7aa2f7" />
                    <Text class="text-[11px] font-medium text-[#d6d6e0]">Reference</Text>
                  </Button>
                  <ExternalEditorButton />
                </View>

                <View class="h-6 shrink-0 flex-row items-center justify-between gap-2 border-b border-[#1c2130] bg-[#0c0e13] px-3">
                  <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#6e9ef8]">
                    {activeFile()!.hunkHeader}
                  </Text>
                  <Text class="shrink-0 text-[10.5px] text-[#6d6d7b]">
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
                </View>

                <View accessibilityLabel={`Diff viewer: ${activeFile()!.name}`} class="min-h-0 flex-1 bg-dev-canvas">
                  <DiffView
                    ref={(node) => { diffViewRef = node; }}
                    class="min-h-0 flex-1 bg-dev-canvas"
                    patch={activeFile()!.patch}
                    language={activeFile()!.name}
                    layout="unified"
                    inline="none"
                    indicators="classic"
                    fontSize={scaleFont(11.5)}
                    lineHeight={23}
                    onScroll={({ offset }) => {
                      invalidateHintsOnScroll();
                      diffScrollY = offset.y;
                    }}
                    renderSeparator={() => <View class="h-0" />}
                    renderHunkActions={
                      canRevertUncommitted() && !isWriteLocked()
                        ? (hunk) => (
                          <Button
                            accessibilityLabel={`Revert hunk ${hunk.index + 1}`}
                            disabled={reverting()}
                            onPress={() => discardHunk(hunk.index, hunk.oldStart, hunk.newStart)}
                            class="h-5 shrink-0 flex-row items-center gap-1 rounded border border-[#4a282b] bg-[#201315] px-1.5 hover:bg-[#31191d] disabled:opacity-40"
                          >
                            <Icon name="refresh" size={9} color="#e68488" />
                            <Text class="text-[10px] font-medium text-[#efb1b4]">Revert hunk</Text>
                          </Button>
                        )
                        : undefined
                    }
                    classes={{
                      side: "bg-dev-canvas",
                      gutter: "bg-dev-canvas px-2",
                      lineNumber: "text-[#545462]",
                      lineNumberAdded: "text-[#4f9f7b]",
                      lineNumberDeleted: "text-[#c85b59]",
                      content: "bg-dev-canvas px-2",
                      lineAdded: "bg-[#11251b]",
                      lineDeleted: "bg-[#291418]",
                      indicatorAdded: "text-[#58dbaa]",
                      indicatorDeleted: "text-[#ff5364]",
                    }}
                    onLineSelectionChange={({ range }) => selectedLines.set(range)}
                  />
                </View>
              </>
            ) : (
              <View class="min-h-0 flex-1 items-center justify-center gap-2 p-6">
                <Icon name="code" size={20} color="#585866" />
                <Text class="text-xs text-[#8a8a98]">
                  {mode() === "against_base" && !props.session.repos.some((repo) => repo.checkoutPhase === "ready")
                    ? "No repositories checked out."
                    : mode() === "attempt_checkpoint"
                    ? "No checkpoint diff recorded for this attempt."
                    : mode() === "uncommitted"
                      ? "No uncommitted changes in this session."
                      : "No modified repositories in this session yet."}
                </Text>
                <ExternalEditorButton />
              </View>
            )}
          </View>
      </View>
    </View>
  );
}
