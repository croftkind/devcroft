import { effect } from "nsh";
import { registerPane, focusPane } from "../navigation/paneRegistry";
import { createDiffVisualController } from "../navigation/vimDiff";
import type { PrController } from "./prController";

export function bindPrPanes(controller: PrController): void {
  const {
    selectedPrId, props, prSidebarItems, effectivePrSidebarCursor, prSidebarCursor, prSidebarRowRefs,
    navigablePrs, effectivePrCursorId, prCursorId, prRowRefs, loadPrDetail, filteredDiffFiles,
    effectiveFileCursorPath, fileCursorPath, jumpToFile, fileSearchOpen, activeFile, fileRefs,
    selection, attachDiffAnchor,
  } = controller;

  // Register Pull Request Home sidebar, list (dashboard only), review changed-files sidebar, and diff panes
  effect(() => {
    const unregHomeSidebar = registerPane({
      id: "sidebar",
      isVisible: () => !selectedPrId() && props.sidebarOpen,
      move: (delta) => {
        const items = prSidebarItems();
        if (!items.length) return;
        const idx = Math.max(0, items.findIndex((item) => item.key === effectivePrSidebarCursor()));
        const next = items[Math.max(0, Math.min(items.length - 1, idx + delta))];
        if (next) {
          prSidebarCursor.set(next.key);
          prSidebarRowRefs.get(next.key)?.reveal({ vertical: "nearest", animated: false });
        }
      },
      top: () => {
        const first = prSidebarItems()[0];
        if (first) {
          prSidebarCursor.set(first.key);
          prSidebarRowRefs.get(first.key)?.reveal({ vertical: "nearest", animated: false });
        }
      },
      bottom: () => {
        const items = prSidebarItems();
        const last = items[items.length - 1];
        if (last) {
          prSidebarCursor.set(last.key);
          prSidebarRowRefs.get(last.key)?.reveal({ vertical: "nearest", animated: false });
        }
      },
      activate: () => {
        prSidebarItems().find((item) => item.key === effectivePrSidebarCursor())?.activate();
      },
      focusFilter: () => {
        props.onSidebarOpen(true);
        setTimeout(() => controller.prSearchInput?.focus(), 0);
        return true;
      },
    });
    const unregList = registerPane({
      id: "pr-list",
      isVisible: () => !selectedPrId(),
      focusTarget: () => controller.prListContainerRef,
      move: (delta) => {
        const list = navigablePrs();
        if (!list.length) return;
        const cur = effectivePrCursorId();
        const idx = Math.max(0, list.findIndex((p) => p.pullRequestId === cur));
        const next = list[Math.max(0, Math.min(list.length - 1, idx + delta))];
        if (next) {
          prCursorId.set(next.pullRequestId);
          prRowRefs.get(next.pullRequestId)?.reveal({ vertical: "nearest", animated: false });
        }
      },
      top: () => {
        const first = navigablePrs()[0];
        if (first) {
          prCursorId.set(first.pullRequestId);
          prRowRefs.get(first.pullRequestId)?.reveal({ vertical: "nearest", animated: false });
        }
      },
      bottom: () => {
        const list = navigablePrs();
        const last = list[list.length - 1];
        if (last) {
          prCursorId.set(last.pullRequestId);
          prRowRefs.get(last.pullRequestId)?.reveal({ vertical: "nearest", animated: false });
        }
      },
      activate: () => {
        const list = navigablePrs();
        const target = list.find((p) => p.pullRequestId === effectivePrCursorId()) ?? list[0];
        if (target) {
          void loadPrDetail(target.pullRequestId);
          focusPane("pr-diff");
        }
      },
      focusFilter: () => {
        props.onSidebarOpen(true);
        setTimeout(() => controller.prSearchInput?.focus(), 0);
        return true;
      },
    });
    const unregDiffFiles = registerPane({
      id: "diff-files",
      isVisible: () => Boolean(selectedPrId()) && props.sidebarOpen,
      focusTarget: () => controller.fileNavContainerRef,
      move: (delta) => {
        const files = filteredDiffFiles();
        if (!files.length) return;
        const cur = effectiveFileCursorPath();
        const idx = Math.max(0, files.findIndex((f) => f.path === cur));
        const next = files[Math.max(0, Math.min(files.length - 1, idx + delta))];
        if (next) {
          fileCursorPath.set(next.path);
        }
      },
      top: () => {
        const first = filteredDiffFiles()[0];
        if (first) fileCursorPath.set(first.path);
      },
      bottom: () => {
        const files = filteredDiffFiles();
        const last = files[files.length - 1];
        if (last) fileCursorPath.set(last.path);
      },
      activate: () => {
        const files = filteredDiffFiles();
        const target = files.find((f) => f.path === effectiveFileCursorPath()) ?? files[0];
        if (target) {
          jumpToFile(target.path);
          focusPane("pr-diff");
        }
      },
      focusFilter: () => {
        if (fileSearchOpen()) controller.fileSearchInput?.focus();
        else fileSearchOpen.set(true);
        return true;
      },
    });
    const getActivePrDiffRefs = () => {
      const path = activeFile()?.path ?? filteredDiffFiles()[0]?.path;
      return path ? { path, refs: fileRefs.get(path) } : null;
    };

    const prDiffVisual = createDiffVisualController({
      paneId: "pr-diff",
      getDiffRef: () => getActivePrDiffRefs()?.refs?.diff,
      getPatch: () => activeFile()?.patch ?? filteredDiffFiles()[0]?.patch ?? "",
      onSelectionChange: (range) => {
        getActivePrDiffRefs()?.refs?.selectLines?.(range);
      },
    });

    const stepPrDiffFile = (delta: number) => {
      const files = filteredDiffFiles();
      if (!files.length) return;
      const cur = activeFile()?.path ?? files[0].path;
      const idx = Math.max(0, files.findIndex((f) => f.path === cur));
      const next = files[Math.max(0, Math.min(files.length - 1, idx + delta))];
      if (next) {
        prDiffVisual.clear();
        jumpToFile(next.path);
      }
    };

    const unregDiff = registerPane({
      id: "pr-diff",
      isVisible: () => Boolean(selectedPrId()),
      focusTarget: () => controller.prDiffContainerRef,
      move: (delta) => {
        if (prDiffVisual.isActive()) {
          prDiffVisual.move(delta);
        } else {
          controller.diffOffset = Math.max(0, controller.diffOffset + delta * 66);
          controller.diffScroll?.scrollTo({ y: controller.diffOffset, animated: false });
        }
      },
      halfPage: (direction) => {
        if (prDiffVisual.isActive()) {
          prDiffVisual.move(direction * 8);
        } else {
          controller.diffOffset = Math.max(0, controller.diffOffset + direction * 280);
          controller.diffScroll?.scrollTo({ y: controller.diffOffset, animated: false });
        }
      },
      top: () => {
        if (prDiffVisual.isActive()) {
          prDiffVisual.top();
        } else {
          controller.diffOffset = 0;
          controller.diffScroll?.scrollTo({ y: 0, animated: false });
        }
      },
      bottom: () => {
        if (prDiffVisual.isActive()) {
          prDiffVisual.bottom();
        } else {
          controller.diffScroll?.scrollToEnd({ animated: false });
        }
      },
      nextChange: () => {
        const active = getActivePrDiffRefs();
        const diffNode = active?.refs?.diff;
        if (!diffNode) return;
        void diffNode.nextHunk().then((idx) => {
          if (idx !== null) void active?.refs?.revealHunk?.(idx);
        });
      },
      prevChange: () => {
        const active = getActivePrDiffRefs();
        const diffNode = active?.refs?.diff;
        if (!diffNode) return;
        void diffNode.previousHunk().then((idx) => {
          if (idx !== null) void active?.refs?.revealHunk?.(idx);
        });
      },
      nextFile: () => stepPrDiffFile(1),
      prevFile: () => stepPrDiffFile(-1),
      toggleFold: () => {
        const active = getActivePrDiffRefs();
        active?.refs?.toggleCollapse?.();
      },
      itemShortcutLabels: { v: "Select lines", c: "Attach" },
      canItemAction: {
        v: () => Boolean(activeFile()?.patch ?? filteredDiffFiles()[0]?.patch),
        c: () => Boolean(selection()),
      },
      itemActions: {
        v: () => prDiffVisual.start(),
        V: () => prDiffVisual.start(),
        c: () => {
          if (prDiffVisual.isActive()) {
            prDiffVisual.commit((nativeRange) => {
              const active = getActivePrDiffRefs();
              const fileRange = active?.refs?.lineMap().toFileRange(nativeRange);
              if (active && fileRange) {
                void attachDiffAnchor(active.path, fileRange);
              }
            });
          } else {
            const sel = selection();
            if (sel) {
              void attachDiffAnchor(sel.path, sel.range);
            }
          }
        },
        y: () => prDiffVisual.yank(),
        escape: () => prDiffVisual.clear(),
      },
    });
    return () => {
      prDiffVisual.dispose();
      unregDiff();
      unregDiffFiles();
      unregList();
      unregHomeSidebar();
    };
  });
}
