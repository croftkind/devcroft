import { Scroll, Text, View, batch, computed, effect, signal, windowSize, type InputRef } from "nsh";
import { Button, DiffView, Menu, MenuItem, type DiffLineRange } from "nsh/base";
import { TaskSideThread } from "./TaskSideThread";
import type { ModelSelection } from "./workspaceModels";
import type { Conversation, InspectorItem, PreviewWorkspace } from "./workspacePreview";
import { Icon } from "./workspaceUI";

export type DiffMode = "Against base" | "Uncommitted" | "Checkpoints";
const diffModes: readonly DiffMode[] = ["Against base", "Uncommitted", "Checkpoints"];
const externalEditors = ["VS Code", "Cursor", "Zed"] as const;

type DemoDiffFile = {
  id: string;
  repo: string;
  folders: string[];
  name: string;
  path: string;
  additions: number;
  deletions: number;
  range: string;
  checkpointRange: string;
  hunkHeader: string;
  patch: string;
  uncommittedPatch: string;
};

type TreeFolder = {
  name: string;
  key: string;
  folders: TreeFolder[];
  files: DemoDiffFile[];
};

const demoDiffsByRepo: Record<string, DemoDiffFile[]> = {
  "cluster-service": [
    {
      id: "cluster-service/internal/auth/public_ephemeral_dashboard_token_service.go",
      repo: "cluster-service",
      folders: ["internal/auth"],
      name: "public_ephemeral_dashboard_token_service.go",
      path: "internal/auth/public_ephemeral_dashboard_token_service.go",
      additions: 84,
      deletions: 12,
      range: "7a19c04→d4e5f6a",
      checkpointRange: "checkpoint a1b2c3d",
      hunkHeader: "@@ -38,14 +38,44 @@ func (s *TokenService) CreateEphemeralDashboardToken",
      patch: [
        "--- a/internal/auth/public_ephemeral_dashboard_token_service.go",
        "+++ b/internal/auth/public_ephemeral_dashboard_token_service.go",
        "@@ -38,7 +38,12 @@ func (s *TokenService) CreateEphemeralDashboardToken",
        " func (s *TokenService) CreateEphemeralDashboardToken(",
        " \tctx context.Context,",
        " \treq *pb.CreateEphemeralDashboardTokenRequest,",
        " ) (*pb.CreateEphemeralDashboardTokenResponse, error) {",
        "-\tallowed, err := s.iam.CheckLegacyClusterAccess(ctx, req.ClusterId)",
        "+\tperms, err := s.iam.GetEffectivePermissions(ctx, req.AccountId, req.ClusterId)",
        "+\tif err != nil || !perms.CanOpenDashboard {",
        '+\t\treturn nil, status.Error(codes.PermissionDenied, "insufficient dashboard permissions")',
        "+\t}",
        "+\ttoken, err := s.cipher.SealCookie(req.ClusterId, 15*time.Minute)",
        '+\tif err != nil { return nil, status.Errorf(codes.Internal, "seal cookie: %v", err) }',
        " \treturn &pb.CreateEphemeralDashboardTokenResponse{Token: token}, nil",
        " }",
      ].join("\n"),
      uncommittedPatch: [
        "--- a/internal/auth/public_ephemeral_dashboard_token_service.go",
        "+++ b/internal/auth/public_ephemeral_dashboard_token_service.go",
        "@@ -42,4 +42,5 @@ func (s *TokenService) CreateEphemeralDashboardToken",
        " \tperms, err := s.iam.GetEffectivePermissions(ctx, req.AccountId, req.ClusterId)",
        " \tif err != nil || !perms.CanOpenDashboard {",
        '+\t\ts.audit.RecordDenied(ctx, req.AccountId, req.ClusterId)',
        ' \t\treturn nil, status.Error(codes.PermissionDenied, "insufficient dashboard permissions")',
        " \t}",
      ].join("\n"),
    },
    {
      id: "cluster-service/internal/auth/cipher.go",
      repo: "cluster-service",
      folders: ["internal/auth"],
      name: "cipher.go",
      path: "internal/auth/cipher.go",
      additions: 38,
      deletions: 6,
      range: "7a19c04→d4e5f6a",
      checkpointRange: "checkpoint a1b2c3d",
      hunkHeader: "@@ -18,9 +18,22 @@ func (c *CookieCipher) SealCookie",
      patch: [
        "--- a/internal/auth/cipher.go",
        "+++ b/internal/auth/cipher.go",
        "@@ -18,8 +18,11 @@ func (c *CookieCipher) SealCookie",
        " func (c *CookieCipher) SealCookie(clusterID string, ttl time.Duration) (string, error) {",
        " \tblock, err := aes.NewCipher(c.key)",
        " \tif err != nil { return \"\", err }",
        " \tgcm, err := cipher.NewGCM(block)",
        " \tif err != nil { return \"\", err }",
        "-\tpayload := fmt.Sprintf(\"%s\", clusterID)",
        "-\treturn base64.URLEncoding.EncodeToString(gcm.Seal(nonce, nonce, []byte(payload), nil)), nil",
        "+\tnonce := make([]byte, gcm.NonceSize())",
        "+\tif _, err := io.ReadFull(rand.Reader, nonce); err != nil { return \"\", err }",
        "+\tpayload := fmt.Sprintf(\"%s:%d\", clusterID, time.Now().Add(ttl).Unix())",
        "+\tsealed := gcm.Seal(nonce, nonce, []byte(payload), nil)",
        "+\treturn \"local:v1:\" + base64.RawURLEncoding.EncodeToString(sealed), nil",
        " }",
      ].join("\n"),
      uncommittedPatch: [
        "--- a/internal/auth/cipher.go",
        "+++ b/internal/auth/cipher.go",
        "@@ -18,2 +18,5 @@ func (c *CookieCipher) SealCookie",
        " func (c *CookieCipher) SealCookie(clusterID string, ttl time.Duration) (string, error) {",
        "+\tif len(c.key) != 32 {",
        "+\t\treturn \"\", fmt.Errorf(\"invalid AES-256 key length: %d\", len(c.key))",
        "+\t}",
        " \tblock, err := aes.NewCipher(c.key)",
      ].join("\n"),
    },
    {
      id: "cluster-service/internal/auth/cipher_test.go",
      repo: "cluster-service",
      folders: ["internal/auth"],
      name: "cipher_test.go",
      path: "internal/auth/cipher_test.go",
      additions: 20,
      deletions: 0,
      range: "7a19c04→d4e5f6a",
      checkpointRange: "checkpoint a1b2c3d",
      hunkHeader: "@@ -1,4 +1,20 @@ func TestCookieCipherMatchesPython",
      patch: [
        "--- a/internal/auth/cipher_test.go",
        "+++ b/internal/auth/cipher_test.go",
        "@@ -1,2 +1,13 @@ func TestCookieCipherMatchesPython",
        " package auth",
        " ",
        "+import (",
        '+\t"strings"',
        '+\t"testing"',
        '+\t"time"',
        "+)",
        "+",
        "+func TestCookieCipherMatchesPython(t *testing.T) {",
        "+\tc := &CookieCipher{key: make([]byte, 32)}",
        '+\ttoken, err := c.SealCookie("qdr-prod-eu-01", 15*time.Minute)',
        '+\tif err != nil || strings.Contains(token, "=") { t.Fatalf("bad token: %v", err) }',
        "+}",
      ].join("\n"),
      uncommittedPatch: [
        "--- a/internal/auth/cipher_test.go",
        "+++ b/internal/auth/cipher_test.go",
        "@@ -10,4 +10,5 @@ func TestCookieCipherMatchesPython",
        " \tc := &CookieCipher{key: make([]byte, 32)}",
        ' \ttoken, err := c.SealCookie("qdr-prod-eu-01", 15*time.Minute)',
        '+\tif !strings.HasPrefix(token, "local:v1:") { t.Fatalf("missing prefix: %s", token) }',
        ' \tif err != nil || strings.Contains(token, "=") { t.Fatalf("bad token: %v", err) }',
        " }",
      ].join("\n"),
    },
  ],
  "qdrant-cloud-config": [
    {
      id: "qdrant-cloud-config/clusters/prod/routing-rules.patch.yaml",
      repo: "qdrant-cloud-config",
      folders: ["clusters", "prod"],
      name: "routing-rules.patch.yaml",
      path: "clusters/prod/routing-rules.patch.yaml",
      additions: 18,
      deletions: 4,
      range: "3c11d9a→9b42e10",
      checkpointRange: "checkpoint 9b42e10",
      hunkHeader: "@@ -12,9 +12,15 @@ spec.routes",
      patch: [
        "--- a/clusters/prod/routing-rules.patch.yaml",
        "+++ b/clusters/prod/routing-rules.patch.yaml",
        "@@ -12,6 +12,9 @@ spec.routes",
        "   routes:",
        "     - match: PathPrefix(`/auth.v1.EphemeralDashboardTokenService`)",
        "       kind: Rule",
        "       services:",
        "-        - name: cluster-api",
        "-          port: 8080",
        "+        - name: cluster-service-grpc",
        "+          port: 8081",
        "+          scheme: h2c",
        "+      middlewares:",
        "+        - name: dashboard-cookie-auth",
      ].join("\n"),
      uncommittedPatch: [
        "--- a/clusters/prod/routing-rules.patch.yaml",
        "+++ b/clusters/prod/routing-rules.patch.yaml",
        "@@ -16,3 +16,4 @@ spec.routes",
        "         - name: cluster-service-grpc",
        "           port: 8081",
        "           scheme: h2c",
        "+          passHostHeader: true",
      ].join("\n"),
    },
    {
      id: "qdrant-cloud-config/clusters/staging/kustomization.yaml",
      repo: "qdrant-cloud-config",
      folders: ["clusters", "staging"],
      name: "kustomization.yaml",
      path: "clusters/staging/kustomization.yaml",
      additions: 6,
      deletions: 0,
      range: "3c11d9a→9b42e10",
      checkpointRange: "checkpoint 9b42e10",
      hunkHeader: "@@ -4,4 +4,10 @@ patches",
      patch: [
        "--- a/clusters/staging/kustomization.yaml",
        "+++ b/clusters/staging/kustomization.yaml",
        "@@ -4,2 +4,8 @@ patches",
        " resources:",
        "   - ../base",
        "+patches:",
        "+  - path: ../prod/routing-rules.patch.yaml",
        "+    target:",
        "+      kind: IngressRoute",
        "+      name: dashboard-token-rpc",
        "+      namespace: qdrant-cloud-staging",
      ].join("\n"),
      uncommittedPatch: [
        "--- a/clusters/staging/kustomization.yaml",
        "+++ b/clusters/staging/kustomization.yaml",
        "@@ -7,3 +7,4 @@ patches",
        "   - path: ../prod/routing-rules.patch.yaml",
        "     target:",
        "       kind: IngressRoute",
        "+      labelSelector: app=cluster-service",
      ].join("\n"),
    },
  ],
};

function diffsForRepository(repoName: string): DemoDiffFile[] {
  const existing = demoDiffsByRepo[repoName];
  if (existing) return existing;
  return [{
    id: `${repoName}/src/service.go`,
    repo: repoName,
    folders: ["src"],
    name: "service.go",
    path: "src/service.go",
    additions: 8,
    deletions: 2,
    range: "main→HEAD",
    checkpointRange: "checkpoint head",
    hunkHeader: "@@ -1,5 +1,11 @@ package service",
    patch: [
      "--- a/src/service.go",
      "+++ b/src/service.go",
      "@@ -1,3 +1,4 @@ package service",
      " package service",
      " ",
      "-func Version() string { return \"v1\" }",
      "+func Version() string { return \"v2\" }",
      "+func Enabled() bool { return true }",
    ].join("\n"),
    uncommittedPatch: [
      "--- a/src/service.go",
      "+++ b/src/service.go",
      "@@ -1,3 +1,4 @@ package service",
      " package service",
      " ",
      "+// Local uncommitted note.",
      " func Version() string { return \"v2\" }",
    ].join("\n"),
  }];
}

function buildFolderTree(repo: string, files: DemoDiffFile[]): TreeFolder[] {
  const roots: TreeFolder[] = [];
  for (const file of files) {
    let siblings = roots;
    let prefix = repo;
    for (const segment of file.folders) {
      prefix = `${prefix}/${segment}`;
      let node = siblings.find((entry) => entry.name === segment);
      if (!node) {
        node = { name: segment, key: prefix, folders: [], files: [] };
        siblings.push(node);
      }
      if (segment === file.folders[file.folders.length - 1]) {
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
      {props.additions > 0 && <Text class={`${textClass} text-[#58b78f]`}>+{props.additions}</Text>}
      {props.deletions > 0 && <Text class={`${textClass} text-[#e16764]`}>-{props.deletions}</Text>}
    </View>
  );
}

function FolderBranch(props: {
  node: TreeFolder;
  activeId: string;
  collapsed: ReadonlySet<string>;
  onToggle: (key: string) => void;
  onSelect: (file: DemoDiffFile) => void;
}) {
  const open = () => !props.collapsed.has(props.node.key);
  return (
    <View class="gap-0.5">
      <View
        role="button"
        accessibilityLabel={`Diff folder ${props.node.name}`}
        accessibilityState={{ expanded: open() }}
        onPress={() => props.onToggle(props.node.key)}
        class="h-7 flex-row items-center gap-1.5 rounded-md border border-transparent px-1.5 hover:bg-[#17171e] focus-visible:border-[#729ce3]"
      >
        <Icon name={open() ? "chevron" : "right"} size={10} color="#686876" />
        <Icon name="folder" size={12} color="#767684" />
        <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#8d8d9c]">{props.node.name}</Text>
      </View>
      {open() && (
        <View class="ml-2.5 gap-0.5 border-l border-[#1f1f26] pl-2">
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
                accessibilityLabel={`Diff file ${file.name}`}
                selected={selected()}
                onPress={() => props.onSelect(file)}
                class="h-7 flex-row items-center gap-1.5 rounded-md border border-transparent px-1.5 hover:bg-[#17171e] selected:border-[#2b3857] selected:bg-[#171f31] focus-visible:border-[#729ce3]"
              >
                <Icon name="file" size={11} color={selected() ? "#7da5f8" : "#6c6c7a"} />
                <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-[11px] ${selected() ? "font-medium text-[#eaedf7]" : "text-[#9b9ba9]"}`}>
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

export function TaskDiff(props: {
  workspace: PreviewWorkspace;
  conversation: Conversation;
  items: InspectorItem[];
  initialRepository?: InspectorItem;
  draft: string;
  threadOpen: boolean;
  onActiveRepositoryChange?: (repoName: string) => void;
  onDraftMessage: (draft: string) => void;
  onSubmitMessage: (text: string) => void;
  onModel: (selection: ModelSelection) => void;
  onApprove: (item: InspectorItem) => void;
  onOpenItem: (item: InspectorItem) => void;
  onOpenEditor: (repository?: InspectorItem) => void;
  onBack: () => void;
  onOpenThreadPanel: () => void;
}) {
  const repositories = computed(() => {
    const taskRepos = props.items.filter(({ section }) => section === "repositories");
    if (taskRepos.length > 0) return taskRepos;
    return [{
      id: props.workspace.id,
      section: "repositories" as const,
      title: props.workspace.name,
      detail: `Task checkout for ${props.workspace.name}.`,
    }];
  });

  const repoEntries = computed(() => repositories().map((repo) => {
    const files = diffsForRepository(repo.title);
    const additions = files.reduce((sum, file) => sum + file.additions, 0);
    const deletions = files.reduce((sum, file) => sum + file.deletions, 0);
    return { repo, files, tree: buildFolderTree(repo.title, files), additions, deletions };
  }));

  const allFiles = computed(() => repoEntries().flatMap((entry) => entry.files));
  const totalAdditions = computed(() => repoEntries().reduce((sum, entry) => sum + entry.additions, 0));
  const totalDeletions = computed(() => repoEntries().reduce((sum, entry) => sum + entry.deletions, 0));

  const mode = signal<DiffMode>("Against base");
  const selectedFileId = signal<string | undefined>();
  const collapsedNodes = signal(new Set<string>());
  const selectedLines = signal<DiffLineRange | null>(null);
  const sideThreadId = signal<string>("main");
  const externalEditor = signal<(typeof externalEditors)[number]>("VS Code");
  const editorOpened = signal(false);
  let sideComposerInput: InputRef | undefined;

  const taskId = computed(() => props.conversation.id);
  effect(() => {
    taskId();
    selectedFileId.set(undefined);
    selectedLines.set(null);
    sideThreadId.set("main");
    editorOpened.set(false);
  });

  effect(() => {
    const initial = props.initialRepository;
    if (initial && initial.section === "repositories") {
      const firstInRepo = allFiles().find((file) => file.repo === initial.title);
      if (firstInRepo) selectedFileId.set(firstInRepo.id);
    }
  });

  const activeFile = computed(() => allFiles().find((file) => file.id === selectedFileId()) ?? allFiles()[0]);
  const activeRepoItem = computed(() => repositories().find((repo) => repo.title === activeFile()?.repo) ?? repositories()[0]);

  effect(() => {
    const repo = activeFile()?.repo;
    if (repo) props.onActiveRepositoryChange?.(repo);
  });

  const toggleNode = (key: string) => collapsedNodes.update((previous) => {
    const next = new Set(previous);
    if (!next.delete(key)) next.add(key);
    return next;
  });

  const selectFile = (file: DemoDiffFile) => batch(() => {
    selectedFileId.set(file.id);
    selectedLines.set(null);
  });

  const taskNumber = () => props.conversation.number ?? props.conversation.id;
  const branch = () => `devcroft-next/task-${taskNumber()}`;
  const activePatch = computed(() => {
    const file = activeFile();
    if (!file) return "";
    return mode() === "Uncommitted" ? file.uncommittedPatch : file.patch;
  });

  const revisionLabel = () => {
    const file = activeFile();
    if (!file) return branch();
    if (mode() === "Uncommitted") return `${branch()} · working tree`;
    if (mode() === "Checkpoints") return `${branch()} · ${file.checkpointRange}`;
    return `${branch()} · ${file.range}`;
  };

  const referenceActiveDiff = () => {
    const file = activeFile();
    if (!file) return;
    const range = selectedLines();
    const lineRef = range
      ? range.start === range.end
        ? `:L${range.start + 1}`
        : `:L${range.start + 1}-L${range.end + 1}`
      : "";
    const token = `@${file.repo}/${file.path}${lineRef} `;
    const existing = props.draft;
    const prefix = existing && !existing.endsWith(" ") ? `${existing} ` : existing;
    batch(() => {
      sideThreadId.set("main");
      props.onOpenThreadPanel();
      props.onDraftMessage(`${prefix}${token}`);
    });
    sideComposerInput?.focus();
  };

  const showFileTree = computed(() => windowSize().width >= 720);
  const taskHeading = () => props.conversation.number
    ? `#${props.conversation.number} ${props.conversation.title}`
    : props.conversation.title;

  return (
    <View accessibilityLabel="Task diff" class="relative min-h-0 min-w-0 flex-1 flex-row bg-[#0a0a0b]">
      <View class="min-h-0 min-w-0 flex-1 p-2.5">
        <View class="min-h-0 flex-1 overflow-hidden rounded-xl border border-[#24242b] bg-[#0e0e12]">
          <View class="h-10 shrink-0 flex-row items-center gap-2 border-b border-[#24242a] bg-[#111115] px-3">
            <Button
              accessibilityLabel="Back to conversation"
              onPress={props.onBack}
              class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#2b2b33] bg-[#17171c] px-2 hover:bg-[#23232a] focus-visible:border-[#729ce3]"
            >
              <Icon name="arrowLeft" size={11} color="#9e9eac" />
              <Text class="text-[11px] font-medium text-[#d2d2dc]">Back</Text>
            </Button>
            <Icon name="code" size={13} color="#7aa2f7" />
            <Text class="shrink-0 text-[12px] font-semibold text-[#eeeef2]">Diff</Text>
            <Text class="shrink-0 text-[11px] text-[#5c5c6a]">·</Text>
            <Text class="min-w-0 shrink line-clamp-1 text-[11px] text-[#838391]">{taskHeading()}</Text>
            <DiffCounts additions={totalAdditions()} deletions={totalDeletions()} size="md" />
            <View class="flex-1" />

            <View class="shrink-0 flex-row items-center rounded-lg border border-[#292931] bg-[#0c0c10] p-0.5">
              {diffModes.map((option) => (
                <Button
                  accessibilityLabel={option}
                  selected={mode() === option}
                  onPress={() => batch(() => { mode.set(option); selectedLines.set(null); })}
                  class="h-[22px] shrink-0 items-center justify-center rounded-md px-2 hover:bg-[#191921] selected:bg-[#1f1f28] focus-visible:border-[#729ce3]"
                >
                  <Text class={`text-[11px] ${mode() === option ? "font-medium text-[#efeff5]" : "text-[#7d7d8c]"}`}>
                    {option}
                  </Text>
                </Button>
              ))}
            </View>

            {windowSize().width >= 920 && (
              <Button
                accessibilityLabel="Open in task editor"
                onPress={() => props.onOpenEditor(activeRepoItem())}
                class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#2b2b33] bg-[#17171c] px-2 hover:bg-[#23232a] focus-visible:border-[#729ce3]"
              >
                <Icon name="file" size={11} color="#9b9ba9" />
                <Text class="text-[11px] font-medium text-[#d6d6e0]">Editor</Text>
              </Button>
            )}

            <View class="h-6 shrink-0 flex-row items-center overflow-hidden rounded-md border border-[#2d3852] bg-[#161a24]">
              <Button
                accessibilityLabel={`Open in ${externalEditor()}`}
                onPress={() => editorOpened.set(true)}
                class="h-full flex-row items-center gap-1 px-2 hover:bg-[#1e2433] focus-visible:bg-[#1e2433]"
              >
                <Icon name="externalLink" size={11} color="#7aa2f7" />
                <Text class="text-[11px] font-medium text-[#dce4f7]">{editorOpened() ? "Opened" : externalEditor()}</Text>
              </Button>
              <Menu
                align="end"
                offset={4}
                popupClass="rounded-lg border border-[#303037] bg-[#151518] p-1 shadow-xl"
                popupStyle={{ width: 140 }}
                trigger={
                  <View
                    role="button"
                    accessibilityLabel="Choose external editor"
                    class="h-full items-center justify-center border-l border-[#2d3852] px-1.5 hover:bg-[#1e2433]"
                  >
                    <Icon name="chevron" size={10} color="#7f93c2" />
                  </View>
                }
              >
                {externalEditors.map((name) => (
                  <MenuItem
                    accessibilityLabel={name}
                    role="menuitemradio"
                    checked={externalEditor() === name}
                    class="relative h-7 flex-row items-center rounded-md px-2 pr-6 hover:bg-[#202026] checked:bg-[#232329] focus:bg-[#282830]"
                    indicatorClass="absolute right-2"
                    indicator={<View>{externalEditor() === name && <Icon name="check" size={11} color="#62c99d" />}</View>}
                    onSelect={() => batch(() => { externalEditor.set(name); editorOpened.set(false); })}
                  >
                    <Text class="text-[11px] text-[#dedee6]">{name}</Text>
                  </MenuItem>
                ))}
              </Menu>
            </View>
          </View>

          <View class="min-h-0 flex-1 flex-row">
            {() => showFileTree() && (
              <View accessibilityLabel="Diff changed files" class="w-[232px] shrink-0 border-r border-[#24242a] bg-[#0e0e12]">
                <View class="flex-row items-center justify-between px-3 pb-1.5 pt-2.5">
                  <Text class="text-[10px] font-semibold uppercase tracking-[0.6px] text-[#6d6d7b]">Files Changed</Text>
                  <Text class="font-mono text-[10px] text-[#6d6d7b]">{allFiles().length}</Text>
                </View>

                <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-1.5 px-1.5 pb-3">
                  {() => repoEntries().map(({ repo, tree, additions, deletions }) => {
                    const repoKey = `repo:${repo.title}`;
                    const open = () => !collapsedNodes().has(repoKey);
                    const isActiveRepo = () => activeFile()?.repo === repo.title;
                    return (
                      <View class="gap-0.5">
                        <View
                          role="button"
                          accessibilityLabel={`Diff repository ${repo.title}`}
                          accessibilityState={{ expanded: open() }}
                          onPress={() => toggleNode(repoKey)}
                          class="h-7 flex-row items-center gap-1 rounded-md border border-transparent px-1 hover:bg-[#17171e] focus-visible:border-[#729ce3]"
                        >
                          <Icon name={open() ? "chevron" : "right"} size={10} color="#6d6d7b" />
                          <Icon name="folder" size={11} color={isActiveRepo() ? "#7aa2f7" : "#7c7c8a"} />
                          <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-[10.5px] ${isActiveRepo() ? "font-semibold text-[#e6e6ee]" : "font-medium text-[#b8b8c4]"}`}>
                            {repo.title}
                          </Text>
                          <DiffCounts additions={additions} deletions={deletions} />
                        </View>
                        {open() && (
                          <View class="ml-2.5 gap-0.5 border-l border-[#1f1f26] pl-2">
                            {tree.map((folder) => (
                              <FolderBranch
                                node={folder}
                                activeId={activeFile()?.id ?? ""}
                                collapsed={collapsedNodes()}
                                onToggle={toggleNode}
                                onSelect={selectFile}
                              />
                            ))}
                          </View>
                        )}
                      </View>
                    );
                  })}
                </Scroll>
              </View>
            )}

            <View class="min-h-0 min-w-0 flex-1 bg-[#0b0b0e]">
              {() => activeFile() ? (
                <>
                  <View class="h-[36px] shrink-0 flex-row items-center gap-2 border-b border-[#24242a] bg-[#0e0e12] px-3">
                    <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                      <Text class="shrink-0 font-mono text-[11px] text-[#6d6d7b]">{activeFile()!.repo}</Text>
                      <Text class="shrink-0 font-mono text-[11px] text-[#4c4c58]">/</Text>
                      <Text class="min-w-0 shrink line-clamp-1 font-mono text-[11px] font-medium text-[#e2e2ea]">{activeFile()!.path}</Text>
                      {windowSize().width >= 1180 && (
                        <View class="shrink-0 flex-row items-center gap-1 pl-1">
                          <Icon name="branch" size={10} color="#636370" />
                          <Text class="font-mono text-[10px] text-[#6e6e7c]">{revisionLabel()}</Text>
                        </View>
                      )}
                    </View>
                    <DiffCounts additions={activeFile()!.additions} deletions={activeFile()!.deletions} />
                    <Button
                      accessibilityLabel="Reference diff in chat"
                      onPress={referenceActiveDiff}
                      class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#2c2c35] bg-[#16161c] px-2 hover:bg-[#22222a] focus-visible:border-[#729ce3]"
                    >
                      <Icon name="link" size={11} color="#7aa2f7" />
                      <Text class="text-[11px] font-medium text-[#d6d6e0]">Reference</Text>
                    </Button>
                  </View>

                  <View class="h-[30px] shrink-0 flex-row items-center justify-between gap-2 border-b border-[#1c2130] bg-[#0f131d] px-3">
                    <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#6e9ef8]">
                      {mode() === "Uncommitted" ? "@@ working tree changes @@" : activeFile()!.hunkHeader}
                    </Text>
                    <Text class="shrink-0 text-[10.5px] text-[#6d6d7b]">
                      {selectedLines()
                        ? selectedLines()!.start === selectedLines()!.end
                          ? `Line ${selectedLines()!.start + 1} selected`
                          : `Lines ${selectedLines()!.start + 1}–${selectedLines()!.end + 1} selected`
                        : "Click lines to reference in chat"}
                    </Text>
                  </View>

                  <View accessibilityLabel={`Diff viewer: ${activeFile()!.name}`} class="min-h-0 flex-1 bg-[#0b0b0e] pt-1">
                    <DiffView
                      class="min-h-0 flex-1 bg-[#0b0b0e]"
                      patch={activePatch()}
                      language={activeFile()!.name}
                      layout="unified"
                      inline="none"
                      indicators="classic"
                      fontSize={12}
                      lineHeight={22}
                      renderSeparator={() => <View class="h-0" />}
                      classes={{
                        side: "bg-[#0b0b0e]",
                        gutter: "bg-[#0b0b0e] px-2",
                        lineNumber: "text-[#545462]",
                        lineNumberAdded: "text-[#4f9f7b]",
                        lineNumberDeleted: "text-[#c85b59]",
                        content: "bg-[#0b0b0e] px-2",
                        lineAdded: "bg-[#11251b]",
                        lineDeleted: "bg-[#291418]",
                        indicatorAdded: "text-[#58b78f]",
                        indicatorDeleted: "text-[#e16764]",
                      }}
                      onLineSelectionChange={({ range }) => selectedLines.set(range)}
                    />
                  </View>
                </>
              ) : (
                <View class="min-h-0 flex-1 items-center justify-center gap-2 p-6">
                  <Icon name="code" size={20} color="#585866" />
                  <Text class="text-xs text-[#8a8a98]">No changed files in this task.</Text>
                </View>
              )}
            </View>
          </View>
        </View>
      </View>

      <TaskSideThread
        open={props.threadOpen}
        conversation={props.conversation}
        items={props.items}
        selectedThreadId={sideThreadId()}
        draft={props.draft}
        placeholderFor={(title) => `Ask ${title} about this diff...`}
        onSelectThread={(id) => sideThreadId.set(id)}
        onDraftMessage={props.onDraftMessage}
        onSubmitMessage={props.onSubmitMessage}
        onModel={props.onModel}
        onApprove={props.onApprove}
        onOpenItem={props.onOpenItem}
        onBack={props.onBack}
        inputRef={(node) => { sideComposerInput = node; }}
      />
    </View>
  );
}
