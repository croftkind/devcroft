import { Scroll, Text, View, batch, cleanup, computed, effect, keymap, signal, windowSize } from "nsh";
import { Button, Editor, Menu, MenuItem } from "nsh/base";
import { TaskSideThread } from "./TaskSideThread";
import type { ModelSelection } from "./workspaceModels";
import type { Conversation, InspectorItem, PreviewWorkspace } from "./workspacePreview";
import { Icon, StatusDot } from "./workspaceUI";

export type DemoFile = {
  folder: string;
  name: string;
  path: string;
  content: string;
};

const repoDemoFiles: Record<string, { files: DemoFile[]; defaultTabs: string[] }> = {
  "cluster-service": {
    files: [
      {
        folder: "cmd/server",
        name: "main.go",
        path: "cmd/server/main.go",
        content: [
          "package main",
          "",
          "import (",
          '\t"log"',
          '\t"net"',
          "",
          '\t"google.golang.org/grpc"',
          '\t"qdrant.io/cluster-service/internal/auth"',
          '\tpb "qdrant.io/shared-proto/auth/v1"',
          ")",
          "",
          "func main() {",
          '\tlis, err := net.Listen("tcp", ":8081")',
          "\tif err != nil {",
          "\t\tlog.Fatal(err)",
          "\t}",
          "",
          "\tsrv := grpc.NewServer()",
          "\tpb.RegisterEphemeralDashboardTokenServiceServer(srv, auth.NewTokenService())",
          "\tlog.Fatal(srv.Serve(lis))",
          "}",
          "",
        ].join("\n"),
      },
      {
        folder: "internal/auth",
        name: "public_ephemeral_dashboard_token_service.go",
        path: "internal/auth/public_ephemeral_dashboard_token_service.go",
        content: [
          "package auth",
          "",
          "import (",
          '\t"context"',
          '\t"time"',
          "",
          '\t"google.golang.org/grpc/codes"',
          '\t"google.golang.org/grpc/status"',
          '\tpb "qdrant.io/shared-proto/auth/v1"',
          ")",
          "",
          "func (s *TokenService) CreateEphemeralDashboardToken(",
          "\tctx context.Context,",
          "\treq *pb.CreateEphemeralDashboardTokenRequest,",
          ") (*pb.CreateEphemeralDashboardTokenResponse, error) {",
          "\tperms, err := s.iam.GetEffectivePermissions(ctx, req.AccountId, req.ClusterId)",
          "\tif err != nil || !perms.CanOpenDashboard {",
          '\t\treturn nil, status.Error(codes.PermissionDenied, "insufficient dashboard permissions")',
          "\t}",
          "",
          "\ttoken, err := s.cipher.SealCookie(req.ClusterId, 15*time.Minute)",
          "\tif err != nil {",
          '\t\treturn nil, status.Errorf(codes.Internal, "seal cookie: %v", err)',
          "\t}",
          "",
          "\treturn &pb.CreateEphemeralDashboardTokenResponse{Token: token}, nil",
          "}",
        ].join("\n"),
      },
      {
        folder: "internal/auth",
        name: "cipher.go",
        path: "internal/auth/cipher.go",
        content: [
          "package auth",
          "",
          "import (",
          '\t"crypto/aes"',
          '\t"crypto/cipher"',
          '\t"crypto/rand"',
          '\t"encoding/base64"',
          '\t"fmt"',
          '\t"io"',
          '\t"time"',
          ")",
          "",
          "type CookieCipher struct {",
          "\tkey []byte",
          "}",
          "",
          "func (c *CookieCipher) SealCookie(clusterID string, ttl time.Duration) (string, error) {",
          "\tblock, err := aes.NewCipher(c.key)",
          "\tif err != nil {",
          "\t\treturn \"\", err",
          "\t}",
          "\tgcm, err := cipher.NewGCM(block)",
          "\tif err != nil {",
          "\t\treturn \"\", err",
          "\t}",
          "\tnonce := make([]byte, gcm.NonceSize())",
          "\tif _, err := io.ReadFull(rand.Reader, nonce); err != nil {",
          "\t\treturn \"\", err",
          "\t}",
          '\tpayload := fmt.Sprintf("%s:%d", clusterID, time.Now().Add(ttl).Unix())',
          "\tsealed := gcm.Seal(nonce, nonce, []byte(payload), nil)",
          '\treturn "local:v1:" + base64.RawURLEncoding.EncodeToString(sealed), nil',
          "}",
        ].join("\n"),
      },
      {
        folder: "internal/auth",
        name: "cipher_test.go",
        path: "internal/auth/cipher_test.go",
        content: [
          "package auth",
          "",
          "import (",
          '\t"strings"',
          '\t"testing"',
          '\t"time"',
          ")",
          "",
          "func TestCookieCipherMatchesPython(t *testing.T) {",
          "\tc := &CookieCipher{key: make([]byte, 32)}",
          '\ttoken, err := c.SealCookie("qdr-prod-eu-01", 15*time.Minute)',
          "\tif err != nil {",
          "\t\tt.Fatalf(\"seal cookie: %v\", err)",
          "\t}",
          '\tif !strings.HasPrefix(token, "local:v1:") || strings.Contains(token, "=") {',
          '\t\tt.Fatalf("unexpected cookie encoding: %s", token)',
          "\t}",
          "}",
        ].join("\n"),
      },
    ],
    defaultTabs: [
      "internal/auth/public_ephemeral_dashboard_token_service.go",
      "internal/auth/cipher.go",
      "internal/auth/cipher_test.go",
      "cmd/server/main.go",
    ],
  },
  "qdrant-cloud-config": {
    files: [
      {
        folder: "deploy/traefik",
        name: "dashboard-token-route.yaml",
        path: "deploy/traefik/dashboard-token-route.yaml",
        content: [
          "apiVersion: traefik.io/v1alpha1",
          "kind: IngressRoute",
          "metadata:",
          "  name: dashboard-token-rpc",
          "  namespace: qdrant-cloud",
          "spec:",
          "  entryPoints:",
          "    - websecure",
          "  routes:",
          "    - match: PathPrefix(`/auth.v1.EphemeralDashboardTokenService`)",
          "      kind: Rule",
          "      services:",
          "        - name: cluster-service-grpc",
          "          port: 8081",
          "          scheme: h2c",
        ].join("\n"),
      },
      {
        folder: "deploy/kustomize/staging",
        name: "kustomization.yaml",
        path: "deploy/kustomize/staging/kustomization.yaml",
        content: [
          "apiVersion: kustomize.config.k8s.io/v1beta1",
          "kind: Kustomization",
          "resources:",
          "  - ../../traefik/dashboard-token-route.yaml",
          "patches:",
          "  - target:",
          "      kind: IngressRoute",
          "      name: dashboard-token-rpc",
          "    patch: |-",
          "      - op: replace",
          "        path: /metadata/namespace",
          "        value: qdrant-cloud-staging",
        ].join("\n"),
      },
    ],
    defaultTabs: [
      "deploy/traefik/dashboard-token-route.yaml",
      "deploy/kustomize/staging/kustomization.yaml",
    ],
  },
  "shared-proto": {
    files: [
      {
        folder: "proto/auth/v1",
        name: "dashboard_token.proto",
        path: "proto/auth/v1/dashboard_token.proto",
        content: [
          'syntax = "proto3";',
          "",
          "package auth.v1;",
          "",
          "service EphemeralDashboardTokenService {",
          "  rpc CreateEphemeralDashboardToken(CreateEphemeralDashboardTokenRequest)",
          "      returns (CreateEphemeralDashboardTokenResponse);",
          "}",
          "",
          "message CreateEphemeralDashboardTokenRequest {",
          "  string account_id = 1;",
          "  string cluster_id = 2;",
          "}",
          "",
          "message CreateEphemeralDashboardTokenResponse {",
          "  string token = 1;",
          "}",
        ].join("\n"),
      },
    ],
    defaultTabs: ["proto/auth/v1/dashboard_token.proto"],
  },
};

export function filesForRepository(repoName: string): { files: DemoFile[]; defaultTabs: string[] } {
  const existing = repoDemoFiles[repoName];
  if (existing) return existing;
  const fallback: DemoFile = {
    folder: "src",
    name: "README.md",
    path: "src/README.md",
    content: `# ${repoName}\n\nTask worktree files for ${repoName}.\n`,
  };
  return { files: [fallback], defaultTabs: [fallback.path] };
}

export function groupByFolder(files: DemoFile[]) {
  const groups = new Map<string, DemoFile[]>();
  for (const file of files) {
    const entries = groups.get(file.folder);
    if (entries) entries.push(file);
    else groups.set(file.folder, [file]);
  }
  return [...groups.entries()].map(([folder, entries]) => ({ folder, files: entries }));
}

export function TaskEditor(props: {
  workspace: PreviewWorkspace;
  conversation: Conversation;
  items: InspectorItem[];
  initialRepository?: InspectorItem;
  draft: string;
  threadOpen: boolean;
  savedFiles: Record<string, string>;
  draftFiles: Record<string, string>;
  onSaveFile: (key: string, content: string) => void;
  onDraftFile: (key: string, content: string) => void;
  onDraftMessage: (draft: string) => void;
  onSubmitMessage: (text: string) => void;
  onModel: (selection: ModelSelection) => void;
  onApprove: (item: InspectorItem) => void;
  onOpenItem: (item: InspectorItem) => void;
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

  const selectedRepoId = signal<string | undefined>(props.initialRepository?.id);
  const openTabsByRepo = signal<Record<string, string[]>>({});
  const activeTabByRepo = signal<Record<string, string>>({});
  const collapsedFolders = signal(new Set<string>());
  const sideThreadId = signal<string>("main");
  const vscodeOpened = signal(false);

  const taskId = computed(() => props.conversation.id);
  effect(() => {
    taskId();
    selectedRepoId.set(props.initialRepository?.id);
    sideThreadId.set("main");
    vscodeOpened.set(false);
  });

  effect(() => {
    const initial = props.initialRepository;
    if (initial && initial.section === "repositories") {
      selectedRepoId.set(initial.id);
    }
  });

  const activeRepo = computed(() => repositories().find(({ id }) => id === selectedRepoId()) ?? repositories()[0]);
  const repoScopeKey = computed(() => `${props.workspace.id}/${props.conversation.id}/${activeRepo().id}`);
  const repoBundle = computed(() => filesForRepository(activeRepo().title));
  const folderGroups = computed(() => groupByFolder(repoBundle().files));

  const openTabPaths = computed(() => openTabsByRepo()[repoScopeKey()] ?? repoBundle().defaultTabs);
  const activeFilePath = computed(() => {
    const saved = activeTabByRepo()[repoScopeKey()];
    const tabs = openTabPaths();
    if (saved && tabs.includes(saved)) return saved;
    return tabs[0];
  });
  const activeFile = computed(() => repoBundle().files.find(({ path }) => path === activeFilePath()));

  const lockOwner = computed(() => {
    const id = activeRepo().lockOwnerId;
    return id ? props.items.find((item) => item.id === id && item.status !== "Completed") : undefined;
  });
  const isLocked = computed(() => !!lockOwner());

  const fileKey = (path: string) => `${repoScopeKey()}/${path}`;
  const savedContent = (file: DemoFile) => props.savedFiles[fileKey(file.path)] ?? file.content;
  const currentContent = (file: DemoFile) => props.draftFiles[fileKey(file.path)] ?? savedContent(file);
  const isFileDirty = (file: DemoFile) => !isLocked() && currentContent(file) !== savedContent(file);
  const activeDirty = computed(() => {
    const file = activeFile();
    return !!file && isFileDirty(file);
  });

  const saveActiveFile = () => {
    const file = activeFile();
    if (!file || isLocked() || !isFileDirty(file)) return;
    props.onSaveFile(fileKey(file.path), currentContent(file));
  };

  cleanup(keymap.bind("mod+s", () => saveActiveFile(), { when: "always", overFocused: true }));

  const openFile = (path: string) => batch(() => {
    const scope = repoScopeKey();
    const tabs = openTabPaths();
    if (!tabs.includes(path)) {
      openTabsByRepo.update((entries) => ({ ...entries, [scope]: [...tabs, path] }));
    }
    activeTabByRepo.update((entries) => ({ ...entries, [scope]: path }));
  });

  const closeTab = (path: string) => batch(() => {
    const scope = repoScopeKey();
    const tabs = openTabPaths();
    const index = tabs.indexOf(path);
    if (index < 0) return;
    const nextTabs = tabs.filter((entry) => entry !== path);
    openTabsByRepo.update((entries) => ({ ...entries, [scope]: nextTabs }));
    if (activeFilePath() === path) {
      const fallback = nextTabs[Math.min(index, nextTabs.length - 1)] ?? "";
      activeTabByRepo.update((entries) => ({ ...entries, [scope]: fallback }));
    }
  });

  const toggleFolder = (folder: string) => collapsedFolders.update((previous) => {
    const key = `${repoScopeKey()}/${folder}`;
    const next = new Set(previous);
    if (!next.delete(key)) next.add(key);
    return next;
  });

  const showExplorer = computed(() => windowSize().width >= 700);

  const openHoldingThread = () => {
    const owner = lockOwner();
    if (!owner) return;
    if (windowSize().width >= 640) {
      batch(() => {
        sideThreadId.set(owner.id);
        props.onOpenThreadPanel();
      });
    } else {
      props.onOpenItem(owner);
    }
  };

  const taskHeading = () => props.conversation.number
    ? `#${props.conversation.number} ${props.conversation.title}`
    : props.conversation.title;

  return (
    <View accessibilityLabel="Task editor" class="relative min-h-0 min-w-0 flex-1 flex-row bg-[#0a0a0b]">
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
            <Icon name="file" size={13} color="#7aa2f7" />
            <Text class="shrink-0 text-[12px] font-semibold text-[#eeeef2]">Editor</Text>
            <Text class="shrink-0 text-[11px] text-[#5c5c6a]">·</Text>
            <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] text-[#838391]">{taskHeading()}</Text>
            <Button
              accessibilityLabel={activeDirty() ? "Save file" : "Saved"}
              disabled={!activeDirty()}
              onPress={saveActiveFile}
              class={`h-6 shrink-0 flex-row items-center gap-1 rounded-md border px-2 focus-visible:border-[#729ce3] ${activeDirty()
                ? "border-[#355c4c] bg-[#162922] hover:bg-[#1d362c]"
                : "border-[#27272e] bg-[#151519] opacity-85"}`}
            >
              <Icon name="check" size={11} color={activeDirty() ? "#62c99d" : "#6c6c79"} />
              <Text class={`text-[11px] font-medium ${activeDirty() ? "text-[#74d6af]" : "text-[#7a7a88]"}`}>
                {activeDirty() ? "Save" : "Saved"}
              </Text>
            </Button>
            <Button
              accessibilityLabel="Open in VS Code"
              onPress={() => vscodeOpened.set(true)}
              class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#2d3852] bg-[#161a24] px-2 hover:bg-[#1e2433] focus-visible:border-[#729ce3]"
            >
              <Icon name="externalLink" size={11} color="#7aa2f7" />
              <Text class="text-[11px] font-medium text-[#dce4f7]">{vscodeOpened() ? "Opened" : "VS Code"}</Text>
            </Button>
          </View>

          {() => lockOwner() && (
            <View accessibilityLabel="Write lock warning" class="shrink-0 flex-row items-center gap-2 border-b border-[#533c18] bg-[#241a0d] px-3 py-1.5">
              <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-x-1.5 gap-y-1">
                <Icon name="lock" size={12} color="#eaa735" />
                <Text class="text-[11px] font-semibold text-[#f1bd57]">Read-only</Text>
                <Text class="text-[11px] text-[#d8b16a]">— {lockOwner()!.title} holds the write lock on</Text>
                <View class="flex-row items-center">
                  <Text class="rounded border border-[#4c3a1d] bg-[#2d2314] px-1.5 py-0.5 font-mono text-[10px] text-[#eedcb8]">{activeRepo().title}</Text>
                  <Text class="text-[11px] text-[#d8b16a]">.</Text>
                </View>
              </View>
              <Button
                accessibilityLabel="Open holding thread"
                onPress={openHoldingThread}
                class="h-6 shrink-0 items-center justify-center rounded-md border border-[#72511e] bg-[#362712] px-2.5 hover:bg-[#463318] focus-visible:border-[#edad48]"
              >
                <Text class="text-[11px] font-medium text-[#f4c668]">Open holding thread</Text>
              </Button>
            </View>
          )}

          <View class="min-h-0 flex-1 flex-row">
            {() => showExplorer() && (
              <View accessibilityLabel="Editor explorer" class="w-[214px] shrink-0 border-r border-[#24242a] bg-[#0e0e12]">
                <View class="border-b border-[#222228] p-2">
                  <Menu
                    align="start"
                    offset={4}
                    popupClass="rounded-lg border border-[#303037] bg-[#151518] p-1 shadow-xl"
                    popupStyle={{ width: 214 }}
                    trigger={
                      <View
                        role="button"
                        accessibilityLabel="Editor repository"
                        accessibilityHint={activeRepo().title}
                        class="h-7 flex-row items-center gap-1.5 rounded-lg border border-[#2a2a32] bg-[#141418] px-2 hover:bg-[#1c1c23] focus-visible:border-[#729ce3]"
                      >
                        <Icon name="folder" size={12} color="#779cf2" />
                        <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] font-medium text-[#e4e4ec]">{activeRepo().title}</Text>
                        {isLocked() && <Icon name="lock" size={11} color="#eaa735" />}
                        <Icon name="chevron" size={11} color="#7c7c8a" />
                      </View>
                    }
                  >
                    {repositories().map((repo) => {
                      const locked = !!repo.lockOwnerId && props.items.some((item) => item.id === repo.lockOwnerId && item.status !== "Completed");
                      return (
                        <MenuItem
                          accessibilityLabel={`Editor repository: ${repo.title}`}
                          role="menuitemradio"
                          checked={repo.id === activeRepo().id}
                          class="relative h-7 flex-row items-center gap-2 rounded-md px-2 pr-6 hover:bg-[#202026] checked:bg-[#232329] focus:bg-[#282830]"
                          indicatorClass="absolute right-2"
                          indicator={<View>{repo.id === activeRepo().id && <Icon name="check" size={11} color="#62c99d" />}</View>}
                          onSelect={() => selectedRepoId.set(repo.id)}
                        >
                          <Icon name={locked ? "lock" : "folder"} size={11} color={locked ? "#eaa735" : "#8b8b99"} />
                          <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#dedee6]">{repo.title}</Text>
                        </MenuItem>
                      );
                    })}
                  </Menu>
                </View>

                <View class="flex-row items-center justify-between px-3 pb-1.5 pt-2.5">
                  <Text class="text-[10px] font-semibold uppercase tracking-[0.6px] text-[#6d6d7b]">Explorer</Text>
                  <Text class="font-mono text-[10px] text-[#6d6d7b]">{repoBundle().files.length}</Text>
                </View>

                <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-0.5 px-1.5 pb-2">
                  {() => folderGroups().map(({ folder, files }) => {
                    const folderKey = `${repoScopeKey()}/${folder}`;
                    const open = () => !collapsedFolders().has(folderKey);
                    return (
                      <View class="gap-0.5">
                        <View
                          role="button"
                          accessibilityLabel={`Folder ${folder}`}
                          accessibilityState={{ expanded: open() }}
                          onPress={() => toggleFolder(folder)}
                          class="h-7 flex-row items-center gap-1.5 rounded-md border border-transparent px-1.5 hover:bg-[#17171e] focus-visible:border-[#729ce3]"
                        >
                          <Icon name={open() ? "chevron" : "right"} size={10} color="#6a6a78" />
                          <Icon name="folder" size={12} color="#7c7c8b" />
                          <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#8d8d9c]">{folder}</Text>
                        </View>
                        {open() && files.map((file) => {
                          const selected = () => activeFile()?.path === file.path;
                          const dirty = () => isFileDirty(file);
                          return (
                            <Button
                              accessibilityLabel={`Open file ${file.name}`}
                              selected={selected()}
                              onPress={() => openFile(file.path)}
                              class="h-7 flex-row items-center gap-1.5 rounded-md border border-transparent pl-5 pr-2 hover:bg-[#17171e] selected:border-[#2b3857] selected:bg-[#171f31] focus-visible:border-[#729ce3]"
                            >
                              <Icon name="file" size={12} color={selected() ? "#7da5f8" : "#6e6e7c"} />
                              <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-[11px] ${selected() ? "font-medium text-[#eaedf7]" : "text-[#9b9ba9]"}`}>
                                {file.name}
                              </Text>
                              {dirty() && <StatusDot color="#e9b343" />}
                            </Button>
                          );
                        })}
                      </View>
                    );
                  })}
                </Scroll>
              </View>
            )}

            <View class="min-h-0 min-w-0 flex-1 bg-[#0b0b0e]">
              <Scroll horizontal scrollbar={false} class="h-[35px] shrink-0 border-b border-[#24242a] bg-[#0e0e12]" contentClass="flex-row items-stretch">
                {() => openTabPaths().map((path) => {
                  const file = repoBundle().files.find((entry) => entry.path === path);
                  if (!file) return null;
                  const active = () => activeFile()?.path === file.path;
                  const dirty = () => isFileDirty(file);
                  return (
                    <View
                      class={`group h-full shrink-0 flex-row items-center border-r border-[#24242a] border-t-2 ${active()
                        ? "border-t-[#5c8af5] bg-[#121217]"
                        : "border-t-transparent bg-[#0e0e12] hover:bg-[#15151b]"}`}
                    >
                      <Button
                        accessibilityLabel={`Tab ${file.name}`}
                        selected={active()}
                        onPress={() => openFile(file.path)}
                        class="h-full flex-row items-center gap-1.5 pl-3 pr-1.5 focus-visible:bg-[#1b1b24]"
                      >
                        <Icon name="file" size={12} color={active() ? "#7da5f8" : "#6b6b78"} />
                        {isLocked() && <Icon name="lock" size={10} color="#eaa735" />}
                        <Text class={`font-mono text-[11px] ${active() ? "font-medium text-[#ececf2]" : "text-[#858594]"}`}>
                          {file.name}
                        </Text>
                        {dirty() && <StatusDot color="#e9b343" />}
                      </Button>
                      <Button
                        accessibilityLabel={`Close tab ${file.name}`}
                        onPress={() => closeTab(file.path)}
                        class={`mr-1.5 h-5 w-5 items-center justify-center rounded hover:bg-[#23232d] focus-visible:border-[#729ce3] ${active() ? "opacity-100" : "opacity-0 group-hover:opacity-100"}`}
                      >
                        <Icon name="close" size={10} color={active() ? "#9696a5" : "#747484"} />
                      </Button>
                    </View>
                  );
                })}
              </Scroll>

              {() => activeFile() ? (
                <>
                  <View class="h-[30px] shrink-0 flex-row items-center justify-between gap-2 border-b border-[#1f1f26] bg-[#0b0b0e] px-3">
                    <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                      <Text class="shrink-0 font-mono text-[11px] text-[#6d6d7b]">{activeRepo().title}</Text>
                      <Text class="shrink-0 font-mono text-[11px] text-[#4c4c58]">/</Text>
                      <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#9b9ba9]">{activeFile()!.path}</Text>
                    </View>
                    <Text class={`shrink-0 font-mono text-[10px] ${isLocked() ? "text-[#7d7d8b]" : activeDirty() ? "text-[#e9b343]" : "text-[#6d6d7b]"}`}>
                      {isLocked() ? "Read-only (Agent Lock)" : activeDirty() ? "Modified" : "Editable"}
                    </Text>
                  </View>
                  <View class="min-h-0 flex-1 bg-[#0b0b0e] pt-1.5">
                    <Editor
                      accessibilityLabel={`Code editor: ${activeFile()!.name}`}
                      class="min-h-0 flex-1 bg-[#0b0b0e]"
                      value={currentContent(activeFile()!)}
                      language={activeFile()!.name}
                      readOnly={isLocked()}
                      fontSize={12.5}
                      lineHeight={21}
                      folding={false}
                      indentGuides={false}
                      activeLine={!isLocked()}
                      classes={{
                        gutter: "bg-[#0b0b0e] px-3",
                        lineNumber: "text-[#545462]",
                        content: "bg-[#0b0b0e] px-2",
                      }}
                      onChange={({ value }) => {
                        if (!isLocked()) props.onDraftFile(fileKey(activeFile()!.path), value);
                      }}
                    />
                  </View>
                </>
              ) : (
                <View class="min-h-0 flex-1 items-center justify-center gap-2 p-6">
                  <Icon name="file" size={20} color="#585866" />
                  <Text class="text-xs text-[#8a8a98]">Select a file from the Explorer to open it.</Text>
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
        placeholderFor={(title) => activeFile() ? `Ask ${title} about this file...` : `Ask ${title}...`}
        onSelectThread={(id) => sideThreadId.set(id)}
        onDraftMessage={props.onDraftMessage}
        onSubmitMessage={props.onSubmitMessage}
        onModel={props.onModel}
        onApprove={props.onApprove}
        onOpenItem={props.onOpenItem}
        onBack={props.onBack}
      />
    </View>
  );
}
