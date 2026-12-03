import { Scroll, Text, View, batch, computed, effect, signal, windowSize, type InputRef, type ViewRef } from "nsh";
import { Button, Input, TextView } from "nsh/base";
import { WorkspaceModelPicker } from "./WorkspaceModelPicker";
import type { ModelSelection } from "./workspaceModels";
import { Icon, IconButton } from "./workspaceUI";

type PrComment = {
  id: string;
  author: string;
  time: string;
  afterLine: number;
  resolvedByDefault?: boolean;
  markdown: string;
};

type DiffRow = {
  index: number;
  kind: "context" | "add" | "del";
  lineNumber: number;
  code: string;
};

type PrFile = {
  path: string;
  folder: string;
  name: string;
  additions: number;
  deletions: number;
  hunkHeader: string;
  rows: DiffRow[];
  comments: PrComment[];
};

type PrSelection = {
  filePath: string;
  startIndex: number;
  endIndex: number;
};

type PrDraftComment = {
  id: string;
  filePath: string;
  afterLine: number;
  rangeLabel: string;
  body: string;
  queued: boolean;
};

type ChatRef = {
  id: string;
  label: string;
};

type ChatEntry = {
  author: "user" | "assistant";
  text: string;
  refs?: ChatRef[];
};

function makeRows(startLine: number, lines: readonly string[]): DiffRow[] {
  let oldNum = startLine;
  let newNum = startLine;
  return lines.map((raw, index) => {
    if (raw.startsWith("+")) {
      return { index, kind: "add", lineNumber: newNum++, code: raw.slice(1) };
    }
    if (raw.startsWith("-")) {
      return { index, kind: "del", lineNumber: oldNum++, code: raw.slice(1) };
    }
    const lineNumber = newNum++;
    oldNum++;
    return { index, kind: "context", lineNumber, code: raw.startsWith(" ") ? raw.slice(1) : raw };
  });
}

const prFilesById: Record<string, { repo: string; files: PrFile[] }> = {
  "pr-74": {
    repo: "cluster-service",
    files: [
      {
        path: "internal/auth/public_ephemeral_dashboard_token_service.go",
        folder: "internal/auth",
        name: "public_ephemeral_dashboard_token_service.go",
        additions: 84,
        deletions: 12,
        hunkHeader: "@@ -38,14 +38,44 @@ func (s *TokenService) CreateEphemeralDashboardToken",
        rows: makeRows(38, [
          " func (s *TokenService) CreateEphemeralDashboardToken(",
          "   ctx context.Context,",
          "   req *pb.CreateEphemeralDashboardTokenRequest,",
          " ) (*pb.CreateEphemeralDashboardTokenResponse, error) {",
          "-  allowed, err := s.iam.CheckLegacyClusterAccess(ctx, req.ClusterId)",
          "+  perms, err := s.iam.GetEffectivePermissions(ctx, req.AccountId, req.ClusterId)",
          "+  if err != nil || !perms.CanOpenDashboard {",
          '+    return nil, status.Error(codes.PermissionDenied, "insufficient dashboard permissions")',
          "+  }",
          "+  token, err := s.cipher.SealCookie(req.ClusterId, 15*time.Minute)",
          '+  if err != nil { return nil, status.Errorf(codes.Internal, "seal cookie: %v", err) }',
          "   return &pb.CreateEphemeralDashboardTokenResponse{Token: token}, nil",
          " }",
        ]),
        comments: [
          {
            id: "pr-74/alex-k",
            author: "alex-k",
            time: "1h ago",
            afterLine: 7,
            markdown: "Should we distinguish an IAM upstream failure (`err != nil`) from an explicit permission denial (`!perms.CanOpenDashboard`) so transient IAM errors return `codes.Unavailable` instead of `codes.PermissionDenied`?",
          },
        ],
      },
      {
        path: "internal/auth/cipher.go",
        folder: "internal/auth",
        name: "cipher.go",
        additions: 38,
        deletions: 6,
        hunkHeader: "@@ -12,10 +12,24 @@ func (c *CookieCipher) SealCookie",
        rows: makeRows(12, [
          " func (c *CookieCipher) SealCookie(clusterID string, ttl time.Duration) (string, error) {",
          "+  nonce := make([]byte, 12)",
          '+  if _, err := io.ReadFull(rand.Reader, nonce); err != nil { return "", err }',
          "-  encoded := base64.URLEncoding.EncodeToString(ciphertext)",
          "+  // Must remain unpadded for Traefik Go middleware parity",
          "+  encoded := base64.RawURLEncoding.EncodeToString(ciphertext)",
          '   return "local:v1:" + encoded, nil',
          " }",
        ]),
        comments: [
          {
            id: "pr-74/sarah-m",
            author: "sarah-m",
            time: "48m ago",
            afterLine: 5,
            markdown: "Confirming: does the Traefik Go middleware reject cookies if `local:v1:` payload length is not a multiple of 4, or is `RawURLEncoding` strictly expected on both sides?",
          },
        ],
      },
      {
        path: "internal/auth/cipher_test.go",
        folder: "internal/auth",
        name: "cipher_test.go",
        additions: 20,
        deletions: 0,
        hunkHeader: "@@ -1,0 +1,20 @@ package auth",
        rows: makeRows(1, [
          "+func TestCookieCipherMatchesPython(t *testing.T) {",
          '+  got, err := cipher.SealCookie("qdr-prod-eu-01", 15*time.Minute)',
          "+  require.NoError(t, err)",
          '+  require.True(t, strings.HasPrefix(got, "local:v1:"))',
          '+  require.NotContains(t, got, "=")',
          "+}",
        ]),
        comments: [
          {
            id: "pr-74/resolved-1",
            author: "alex-k",
            time: "2h ago",
            afterLine: 4,
            resolvedByDefault: true,
            markdown: "Nice check asserting unpadded `RawURLEncoding` with `require.NotContains(t, got, \"=\")`.",
          },
        ],
      },
    ],
  },
  "pr-19": {
    repo: "qdrant-cloud-config",
    files: [
      {
        path: "clusters/prod/routing-rules.patch.yaml",
        folder: "clusters/prod",
        name: "routing-rules.patch.yaml",
        additions: 24,
        deletions: 4,
        hunkHeader: "@@ -12,9 +12,15 @@ spec.routes",
        rows: makeRows(12, [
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
        ]),
        comments: [
          {
            id: "pr-19/routing-check",
            author: "maria-r",
            time: "35m ago",
            afterLine: 6,
            markdown: "Should staging route to `cluster-service-grpc` immediately after PR #74 merges?",
          },
        ],
      },
    ],
  },
  "pr-69": {
    repo: "cluster-service",
    files: [
      {
        path: "internal/auth/cipher.go",
        folder: "internal/auth",
        name: "cipher.go",
        additions: 28,
        deletions: 9,
        hunkHeader: "@@ -12,6 +12,9 @@ func (c *CookieCipher) SealCookie",
        rows: makeRows(12, [
          " func (c *CookieCipher) SealCookie(clusterID string, ttl time.Duration) (string, error) {",
          "-  encoded := base64.URLEncoding.EncodeToString(ciphertext)",
          "+  encoded := base64.RawURLEncoding.EncodeToString(ciphertext)",
          '   return "local:v1:" + encoded, nil',
          " }",
        ]),
        comments: [],
      },
    ],
  },
};

function formatRange(file: PrFile, startIndex: number, endIndex: number) {
  const from = file.rows[startIndex]?.lineNumber ?? startIndex + 1;
  const to = file.rows[endIndex]?.lineNumber ?? endIndex + 1;
  return from === to ? `L${from}` : `L${from}-L${to}`;
}

function PrFileCard(props: {
  file: PrFile;
  selected: () => boolean;
  focusedCommentId: () => string | undefined;
  collapsed: () => boolean;
  viewed: () => boolean;
  showingResolved: () => boolean;
  comments: () => PrComment[];
  unresolved: () => PrComment[];
  resolved: () => PrComment[];
  drafts: () => PrDraftComment[];
  selection: () => PrSelection | null;
  composerOpen: () => boolean;
  editingDraftId: () => string | null;
  draftCommentText: () => string;
  firstUnresolvedId: () => string | undefined;
  isCommentResolved: (c: PrComment) => boolean;
  onCardRef: (node: ViewRef) => void;
  onCardLayout: (node: ViewRef) => void;
  onCommentRef: (commentId: string, node: ViewRef) => void;
  onCommentLayout: (commentId: string, node: ViewRef) => void;
  onToggleCollapse: () => void;
  onToggleViewed: () => void;
  onToggleShowResolved: () => void;
  onPressRow: (rowIndex: number) => void;
  onClearSelection: () => void;
  onOpenComposer: () => void;
  onDraftTextChange: (text: string) => void;
  onSaveDraft: () => void;
  onEditDraft: (draft: PrDraftComment) => void;
  onToggleDraftQueued: (id: string) => void;
  onPostDraft: (id: string) => void;
  onDiscardDraft: (id: string) => void;
  onAddReference: (label: string) => void;
  onResolve: (id: string) => void;
}) {
  const file = props.file;
  const visibleComments = () => props.showingResolved() ? props.comments() : props.unresolved();
  const fileSelection = () => {
    const sel = props.selection();
    return sel && sel.filePath === file.path ? sel : null;
  };
  const selectedRangeLabel = () => {
    const sel = fileSelection();
    return sel ? formatRange(file, sel.startIndex, sel.endIndex) : "";
  };
  const selectedDistinctCount = () => {
    const sel = fileSelection();
    if (!sel) return 0;
    const nums = new Set<number>();
    for (let i = sel.startIndex; i <= sel.endIndex; i++) {
      const row = file.rows[i];
      if (row) nums.add(row.lineNumber);
    }
    return nums.size;
  };

  let cardNode: ViewRef | undefined;
  return (
    <View
      ref={(node) => { cardNode = node; props.onCardRef(node); }}
      onLayout={() => { if (cardNode) props.onCardLayout(cardNode); }}
      accessibilityLabel={`PR diff card ${file.name}`}
      class={`overflow-hidden rounded-xl border bg-[#0e0e12] ${props.selected() && !props.focusedCommentId() ? "border-[#384d7a]" : "border-[#24242b]"}`}
    >
      <View class={`h-9 flex-row items-center gap-2 bg-[#111116] px-3 ${props.collapsed() ? "" : "border-b border-[#24242a]"}`}>
        <Button
          accessibilityLabel={`Toggle ${file.name}`}
          onPress={props.onToggleCollapse}
          class="min-w-0 flex-1 flex-row items-center gap-1.5"
        >
          <Icon name={props.collapsed() ? "right" : "chevron"} size={11} color="#7c7c8a" />
          <Text class={`min-w-0 shrink line-clamp-1 font-mono text-[11.5px] font-medium ${props.viewed() && props.collapsed() ? "text-[#8e8e9c]" : "text-[#e6e6ee]"}`}>{file.path}</Text>
          <Text class="shrink-0 font-mono text-[10.5px] text-[#58b78f]">+{file.additions}</Text>
          {file.deletions > 0 && <Text class="shrink-0 font-mono text-[10.5px] text-[#e16764]">-{file.deletions}</Text>}
          {() => props.unresolved().length > 0 && (
            <Text class="shrink-0 rounded border border-[#6e4e1e] bg-[#2e2212] px-1.5 py-0.5 font-mono text-[10px] text-[#f2be5c]">
              {props.unresolved().length} unresolved
            </Text>
          )}
          {() => props.drafts().length > 0 && (
            <Text class="shrink-0 rounded border border-[#493b70] bg-[#221b36] px-1.5 py-0.5 font-mono text-[10px] text-[#c2aff8]">
              {props.drafts().length} {props.drafts().length === 1 ? "draft" : "drafts"}
            </Text>
          )}
        </Button>

        {() => props.resolved().length > 0 && (
          <Button
            accessibilityLabel={props.showingResolved() ? `Hide resolved in ${file.name}` : `Show ${props.resolved().length} resolved in ${file.name}`}
            onPress={props.onToggleShowResolved}
            class="h-6 shrink-0 items-center justify-center rounded-md border border-[#2b2b34] bg-[#16161c] px-2 hover:bg-[#22222a]"
          >
            <Text class="text-[10.5px] text-[#9b9ba9]">{props.showingResolved() ? "Hide resolved" : `Show ${props.resolved().length} resolved`}</Text>
          </Button>
        )}

        <Button
          accessibilityLabel={`Reference ${file.name}`}
          onPress={() => {
            const label = selectedRangeLabel() ? `${file.name} ${selectedRangeLabel()}` : file.name;
            props.onAddReference(label);
          }}
          class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#2b2b34] bg-[#16161c] px-2 hover:bg-[#22222a]"
        >
          <Icon name="link" size={10} color="#7aa2f7" />
          <Text class="text-[10.5px] font-medium text-[#d6d6e0]">
            {selectedDistinctCount() > 0 ? `Reference (${selectedDistinctCount()})` : "Reference"}
          </Text>
        </Button>

        <Button
          accessibilityLabel={`Mark ${file.name} viewed`}
          selected={props.viewed()}
          onPress={props.onToggleViewed}
          class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#2b2b34] bg-[#16161c] px-2 hover:bg-[#22222a] selected:border-[#2c5742] selected:bg-[#14271e]"
        >
          <View class={`h-3 w-3 items-center justify-center rounded-[3px] border ${props.viewed() ? "border-[#58b78f] bg-[#1e4030]" : "border-[#565664]"}`}>
            {props.viewed() && <Icon name="check" size={9} color="#62c99d" />}
          </View>
          <Text class={`text-[10.5px] ${props.viewed() ? "text-[#74d6af]" : "text-[#a5a5b3]"}`}>Viewed</Text>
        </Button>
      </View>

      {() => !props.collapsed() && (
        <View class="bg-[#0b0b0e] pb-1.5">
          <View class="h-7 flex-row items-center justify-between gap-2 border-b border-[#1c2130] bg-[#0f131d] px-3">
            <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[10.5px] text-[#6e9ef8]">{file.hunkHeader}</Text>
            <Text class="shrink-0 text-[10px] text-[#6d6d7b]">Click lines to comment or reference</Text>
          </View>

          <View class="pt-1">
            {file.rows.map((row) => {
              const isSelected = () => {
                const sel = fileSelection();
                return !!sel && row.index >= sel.startIndex && row.index <= sel.endIndex;
              };
              const isSelStart = () => fileSelection()?.startIndex === row.index;
              const isSelEnd = () => fileSelection()?.endIndex === row.index;
              const rowBg = () => {
                if (isSelected()) return row.kind === "del" ? "bg-[#2e1c28]" : "bg-[#14233b]";
                if (row.kind === "add") return "bg-[#10231a]";
                if (row.kind === "del") return "bg-[#281317]";
                return "bg-[#0b0b0e]";
              };
              const borderClass = () => {
                if (!isSelected()) return "border-transparent";
                return [
                  "border-x border-[#4c6eb8]",
                  isSelStart() ? "border-t border-t-[#4c6eb8]" : "",
                  isSelEnd() ? "border-b border-b-[#4c6eb8]" : "",
                ].filter(Boolean).join(" ");
              };
              const numColor = row.kind === "add" ? "text-[#4e9975]" : row.kind === "del" ? "text-[#b85a5a]" : "text-[#545462]";
              const codeColor = row.kind === "add" ? "text-[#d5e8de]" : row.kind === "del" ? "text-[#e5c9cc]" : "text-[#a4a4b2]";

              return (
                <>
                  <Button
                    accessibilityLabel={`${file.name} line ${row.lineNumber} ${row.kind}`}
                    onPress={() => props.onPressRow(row.index)}
                    class={`min-h-[22px] flex-row items-center px-2 hover:bg-[#171b26] ${rowBg()} ${borderClass()}`}
                  >
                    <Text class={`w-8 shrink-0 pr-2 text-right font-mono text-[11px] ${numColor}`}>{row.lineNumber}</Text>
                    <Text class={`w-4 shrink-0 text-center font-mono text-[11px] ${row.kind === "add" ? "text-[#58b78f]" : row.kind === "del" ? "text-[#e16764]" : "text-transparent"}`}>
                      {row.kind === "add" ? "+" : row.kind === "del" ? "-" : " "}
                    </Text>
                    <Text class={`min-w-0 flex-1 pl-2 font-mono text-[11.5px] leading-[20px] ${codeColor}`}>{row.code}</Text>
                  </Button>

                  {() => isSelEnd() && !props.composerOpen() && (
                    <View
                      accessibilityLabel="Selected lines bar"
                      class="mx-2 my-1.5 flex-row items-center gap-2 rounded-lg border border-[#3a4a70] bg-[#131826] px-3 py-1.5"
                    >
                      <Text class="min-w-0 flex-1 font-mono text-[11px] font-medium text-[#8ab4fb]">
                        Selected {selectedRangeLabel()}
                      </Text>
                      <Button
                        accessibilityLabel="Clear line selection"
                        onPress={props.onClearSelection}
                        class="h-6 items-center justify-center rounded px-2 hover:bg-[#1e263b]"
                      >
                        <Text class="text-[11px] text-[#9b9ba9]">Clear</Text>
                      </Button>
                      <Button
                        accessibilityLabel="Add line comment"
                        onPress={props.onOpenComposer}
                        class="h-6 flex-row items-center gap-1 rounded-md border border-[#343a4d] bg-[#1a1f2e] px-2.5 hover:bg-[#23293d] focus-visible:border-[#729ce3]"
                      >
                        <Icon name="edit" size={10} color="#c8c8d4" />
                        <Text class="text-[11px] font-medium text-[#e4e4ec]">Add line comment</Text>
                      </Button>
                      <Button
                        accessibilityLabel="Reference in chat"
                        onPress={() => props.onAddReference(`${file.name} ${selectedRangeLabel()}`)}
                        class="h-6 flex-row items-center gap-1 rounded-md bg-[#ededf2] px-2.5 hover:bg-white focus-visible:border-[#729ce3]"
                      >
                        <Icon name="link" size={10} color="#16161c" />
                        <Text class="text-[11px] font-semibold text-[#141419]">Reference in chat</Text>
                      </Button>
                    </View>
                  )}

                  {() => isSelEnd() && props.composerOpen() && (
                    <View
                      accessibilityLabel="Draft comment editor"
                      class="mx-2 my-1.5 gap-2 rounded-lg border border-[#3e4f78] bg-[#121622] p-3"
                    >
                      <View class="flex-row items-center justify-between gap-2">
                        <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                          <Text class="shrink-0 text-[11px] font-semibold text-[#8ab4fb]">
                            {props.editingDraftId() ? "Edit review draft" : "New review draft"}
                          </Text>
                          <Text class="text-[11px] text-[#55607d]">·</Text>
                          <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[10.5px] text-[#858fa8]">
                            {file.name}:{selectedRangeLabel()}
                          </Text>
                        </View>
                        <Text class="shrink-0 font-mono text-[10px] text-[#757a8c]">Queued for GitHub review</Text>
                      </View>
                      <Input
                        accessibilityLabel="Draft review comment"
                        autoFocus
                        multiline
                        class="h-16 rounded-lg border border-[#2c3347] bg-[#0b0d14] p-2.5 text-[12px] text-[#ededf2] placeholder:text-[#6f7485] focus:border-[#6a8ce0]"
                        placeholder="Write a review comment..."
                        value={props.draftCommentText()}
                        onChange={({ value }) => props.onDraftTextChange(value)}
                      />
                      <View class="flex-row items-center justify-end gap-2">
                        <Button
                          accessibilityLabel="Cancel draft comment"
                          onPress={props.onClearSelection}
                          class="h-6 items-center justify-center rounded px-2 hover:bg-[#1e2436]"
                        >
                          <Text class="text-[11px] text-[#9b9ba9]">Cancel</Text>
                        </Button>
                        <Button
                          accessibilityLabel="Add Draft Comment"
                          disabled={!props.draftCommentText().trim()}
                          onPress={props.onSaveDraft}
                          class="h-6 items-center justify-center rounded-md bg-[#ededf2] px-3 hover:bg-white disabled:opacity-45"
                        >
                          <Text class="text-[11px] font-semibold text-[#141419]">
                            {props.editingDraftId() ? "Save Draft" : "Add Draft Comment"}
                          </Text>
                        </Button>
                      </View>
                    </View>
                  )}

                  {() => visibleComments().filter((c) => c.afterLine === row.index).map((comment) => {
                    const isResolved = props.isCommentResolved(comment);
                    const isFocused = () => props.focusedCommentId() === comment.id;
                    let commentNode: ViewRef | undefined;
                    return (
                      <View
                        ref={(node) => { commentNode = node; props.onCommentRef(comment.id, node); }}
                        onLayout={() => { if (commentNode) props.onCommentLayout(comment.id, commentNode); }}
                        accessibilityLabel={`PR comment card ${comment.author}`}
                        class={`mx-2 my-1.5 gap-2 rounded-lg border p-3 ${isFocused() ? "border-[#eab044] bg-[#241b0f]" : "border-[#6e4f1e] bg-[#1a150e]"}`}
                      >
                        <View class="flex-row items-center gap-2">
                          <Text class="text-[11.5px] font-semibold text-[#f0f0f5]">{comment.author}</Text>
                          <Text class={`rounded px-1.5 py-0.5 text-[10px] font-medium ${isResolved ? "bg-[#1a3326] text-[#6cd095]" : "bg-[#382711] text-[#f2be5c]"}`}>
                            {isResolved ? "Resolved" : "Unresolved"}
                          </Text>
                          <Text class="flex-1 text-[10.5px] text-[#7c7c89]">{comment.time}</Text>
                          <Button
                            accessibilityLabel={`Ref comment by ${comment.author}`}
                            onPress={() => props.onAddReference(`${file.name} L${row.lineNumber}`)}
                            class="h-6 flex-row items-center gap-1 rounded-md border border-[#3a3022] bg-[#211b13] px-2 hover:bg-[#2d2418]"
                          >
                            <Icon name="link" size={10} color="#9e9eac" />
                            <Text class="text-[10.5px] text-[#c8c4bc]">Ref</Text>
                          </Button>
                          {!isResolved && (
                            <Button
                              accessibilityLabel={props.firstUnresolvedId() === comment.id ? "Resolve comment" : `Resolve comment by ${comment.author}`}
                              onPress={() => props.onResolve(comment.id)}
                              class="h-6 items-center justify-center rounded-md border border-[#3a3022] bg-[#251e14] px-2.5 hover:bg-[#32281b]"
                            >
                              <Text class="text-[10.5px] font-medium text-[#e6e2da]">Resolve</Text>
                            </Button>
                          )}
                        </View>
                        <TextView
                          markdown={comment.markdown}
                          options={{ html: false, math: false }}
                          class="text-[12px] text-[#dcd8d0]"
                          classes={{
                            root: "gap-1",
                            paragraph: "m-0 text-[12px] leading-[19px] text-[#dcd8d0]",
                            code: "font-mono text-[11px] text-[#ece8e0] rounded border border-[#453a2a] bg-[#241e16]",
                          }}
                        />
                      </View>
                    );
                  })}

                  {() => props.drafts().filter((d) => d.afterLine === row.index && d.id !== props.editingDraftId()).map((entry) => (
                    <View
                      accessibilityLabel={`Your Draft ${entry.rangeLabel}`}
                      class="mx-2 my-1.5 gap-2 rounded-lg border border-[#4c3e75] bg-[#151221] p-3"
                    >
                      <View class="flex-row items-center gap-2">
                        <Icon name="edit" size={11} color="#bba7f7" />
                        <Text class="text-[11.5px] font-semibold text-[#d2c2fb]">Your Draft</Text>
                        <Text class="font-mono text-[10.5px] text-[#857fa0]">{entry.rangeLabel}</Text>
                        <Text class="rounded bg-[#241d38] px-1.5 py-0.5 font-mono text-[10px] text-[#a799d4]">
                          {entry.queued ? "Queued for GitHub review" : "Saved locally"}
                        </Text>
                      </View>
                      <Text class="text-[12px] leading-[18px] text-[#e6e4ee]">{entry.body}</Text>
                      <View class="flex-row items-center gap-2 pt-0.5">
                        <Button
                          accessibilityLabel={`Edit draft ${entry.rangeLabel}`}
                          onPress={() => props.onEditDraft(entry)}
                          class="h-6 items-center justify-center rounded-md border border-[#342e48] bg-[#1d192b] px-2 hover:bg-[#28223a]"
                        >
                          <Text class="text-[10.5px] text-[#d5d0e6]">Edit</Text>
                        </Button>
                        <Button
                          accessibilityLabel={entry.queued ? `Unqueue draft ${entry.rangeLabel}` : `Queue draft ${entry.rangeLabel}`}
                          onPress={() => props.onToggleDraftQueued(entry.id)}
                          class="h-6 items-center justify-center rounded-md border border-[#342e48] bg-[#1d192b] px-2 hover:bg-[#28223a]"
                        >
                          <Text class="text-[10.5px] text-[#d5d0e6]">{entry.queued ? "Unqueue" : "Queue"}</Text>
                        </Button>
                        <View class="flex-1" />
                        <Button
                          accessibilityLabel="Post to GitHub"
                          onPress={() => props.onPostDraft(entry.id)}
                          class="h-6 items-center justify-center rounded-md border border-[#2a5c44] bg-[#13291f] px-2.5 hover:bg-[#1a382a]"
                        >
                          <Text class="text-[10.5px] font-medium text-[#6cd095]">Post to GitHub</Text>
                        </Button>
                        <Button
                          accessibilityLabel="Discard draft"
                          onPress={() => props.onDiscardDraft(entry.id)}
                          class="h-6 items-center justify-center rounded px-2 hover:bg-[#241d38]"
                        >
                          <Text class="text-[10.5px] text-[#8d8a9c]">Discard</Text>
                        </Button>
                      </View>
                    </View>
                  ))}
                </>
              );
            })}
          </View>
        </View>
      )}
    </View>
  );
}

export function PullRequestView(props: {
  item: {
    id: string;
    title: string;
    detail: string;
    subtitle?: string;
    additions?: string;
    deletions?: string;
    checkpoint?: string;
  };
  resolvedComments: string[];
  chatOpen: boolean;
  onResolve: (id: string) => void;
  onApprovePr?: () => void;
  onToggleChat: () => void;
}) {
  const sidebarTab = signal<"files" | "unresolved">("files");
  const selectedFilePath = signal<string>();
  const focusedCommentId = signal<string>();
  const collapsedTreeNodes = signal(new Set<string>());
  const collapsedFiles = signal(new Set<string>());
  const viewedFiles = signal(new Set<string>());
  const showResolvedFiles = signal(new Set<string>());
  const selection = signal<PrSelection | null>(null);
  const composerOpen = signal(false);
  const editingDraftId = signal<string | null>(null);
  const draftCommentText = signal("");
  const draftsByPr = signal<Record<string, PrDraftComment[]>>({});
  const postedByPr = signal<Record<string, Record<string, PrComment[]>>>({});
  const attachedRefsByPr = signal<Record<string, ChatRef[]>>({});
  const messagesByPr = signal<Record<string, ChatEntry[]>>({});
  const draft = signal("");
  const modelSelection = signal<ModelSelection>({ model: "sonnet", effort: "Medium" });
  const fileCardRefs = new Map<string, ViewRef>();
  const commentRefs = new Map<string, ViewRef>();
  let pendingRevealFilePath: string | undefined;
  let pendingRevealCommentId: string | undefined;
  let chatInput: InputRef | undefined;
  let nextDraftId = 0;

  const prId = computed(() => props.item.id);
  const prData = computed(() => prFilesById[prId()] ?? prFilesById["pr-74"]);
  const prNumber = () => props.item.title.split(" · ")[0];

  const folderGroups = computed(() => {
    const groups = new Map<string, PrFile[]>();
    for (const file of prData().files) {
      const list = groups.get(file.folder);
      if (list) list.push(file);
      else groups.set(file.folder, [file]);
    }
    return [...groups.entries()].map(([folder, files]) => ({ folder, files }));
  });

  const clearSelection = () => batch(() => {
    selection.set(null);
    composerOpen.set(false);
    editingDraftId.set(null);
    draftCommentText.set("");
  });

  effect(() => {
    prId();
    fileCardRefs.clear();
    commentRefs.clear();
    pendingRevealFilePath = undefined;
    pendingRevealCommentId = undefined;
    selectedFilePath.set(prData().files[0]?.path);
    focusedCommentId.set(undefined);
    sidebarTab.set("files");
    clearSelection();
  });

  const toggleTreeNode = (key: string) => collapsedTreeNodes.update((prev) => {
    const next = new Set(prev);
    if (!next.delete(key)) next.add(key);
    return next;
  });

  const ensureFileExpanded = (path: string) => {
    const key = `${prId()}/${path}`;
    if (collapsedFiles().has(key)) {
      collapsedFiles.update((prev) => {
        const next = new Set(prev);
        next.delete(key);
        return next;
      });
    }
  };

  const navigateToFile = (path: string) => {
    const wasCollapsed = collapsedFiles().has(`${prId()}/${path}`);
    pendingRevealCommentId = undefined;
    pendingRevealFilePath = wasCollapsed ? path : undefined;
    batch(() => {
      selectedFilePath.set(path);
      focusedCommentId.set(undefined);
      ensureFileExpanded(path);
    });
    if (!wasCollapsed) {
      fileCardRefs.get(path)?.reveal({ vertical: "start", animated: false });
    }
  };

  const navigateToComment = (filePath: string, commentId: string) => {
    const wasCollapsed = collapsedFiles().has(`${prId()}/${filePath}`);
    pendingRevealFilePath = undefined;
    pendingRevealCommentId = wasCollapsed ? commentId : undefined;
    batch(() => {
      selectedFilePath.set(filePath);
      focusedCommentId.set(commentId);
      ensureFileExpanded(filePath);
    });
    if (!wasCollapsed) {
      const commentNode = commentRefs.get(commentId);
      if (commentNode) {
        commentNode.reveal({ vertical: "center", animated: false });
      } else {
        fileCardRefs.get(filePath)?.reveal({ vertical: "start", animated: false });
      }
    }
  };

  const prDrafts = computed(() => draftsByPr()[prId()] ?? []);
  const queuedDrafts = computed(() => prDrafts().filter((entry) => entry.queued));
  const attachedRefs = computed(() => attachedRefsByPr()[prId()] ?? []);

  const fileComments = (file: PrFile) => [
    ...file.comments,
    ...(postedByPr()[prId()]?.[file.path] ?? []),
  ];

  const isCommentResolved = (comment: PrComment) =>
    !!comment.resolvedByDefault || props.resolvedComments.includes(comment.id);

  const unresolvedInFile = (file: PrFile) => fileComments(file).filter((c) => !isCommentResolved(c));
  const resolvedInFile = (file: PrFile) => fileComments(file).filter((c) => isCommentResolved(c));
  const draftsInFile = (file: PrFile) => prDrafts().filter((d) => d.filePath === file.path);

  const allUnresolved = computed(() =>
    prData().files.flatMap((file) => unresolvedInFile(file).map((comment) => ({ file, comment }))));

  const viewedCount = computed(() =>
    prData().files.filter((file) => viewedFiles().has(`${prId()}/${file.path}`)).length);

  const toggleViewed = (path: string) => {
    const key = `${prId()}/${path}`;
    const markingViewed = !viewedFiles().has(key);
    batch(() => {
      viewedFiles.update((prev) => {
        const next = new Set(prev);
        if (markingViewed) next.add(key);
        else next.delete(key);
        return next;
      });
      collapsedFiles.update((prev) => {
        const next = new Set(prev);
        if (markingViewed) next.add(key);
        else next.delete(key);
        return next;
      });
      if (markingViewed && selection()?.filePath === path) {
        clearSelection();
      }
    });
  };

  const toggleCollapseFile = (path: string) => collapsedFiles.update((prev) => {
    const key = `${prId()}/${path}`;
    const next = new Set(prev);
    if (!next.delete(key)) next.add(key);
    return next;
  });

  const toggleShowResolved = (path: string) => showResolvedFiles.update((prev) => {
    const key = `${prId()}/${path}`;
    const next = new Set(prev);
    if (!next.delete(key)) next.add(key);
    return next;
  });

  const pressRow = (filePath: string, rowIndex: number) => batch(() => {
    selectedFilePath.set(filePath);
    const prev = selection();
    if (!prev || prev.filePath !== filePath) {
      selection.set({ filePath, startIndex: rowIndex, endIndex: rowIndex });
      composerOpen.set(false);
      editingDraftId.set(null);
      draftCommentText.set("");
      return;
    }
    if (prev.startIndex === rowIndex && prev.endIndex === rowIndex) {
      clearSelection();
      return;
    }
    const startIndex = Math.min(prev.startIndex, rowIndex);
    const endIndex = Math.max(prev.endIndex, rowIndex);
    selection.set({ filePath, startIndex, endIndex });
    composerOpen.set(false);
    editingDraftId.set(null);
    draftCommentText.set("");
  });

  const addChatReference = (label: string) => {
    const id = `${prId()}:${label}`;
    batch(() => {
      attachedRefsByPr.update((entries) => {
        const current = entries[prId()] ?? [];
        if (current.some((ref) => ref.id === id)) return entries;
        return { ...entries, [prId()]: [...current, { id, label }] };
      });
      if (!props.chatOpen) props.onToggleChat();
    });
    clearSelection();
    chatInput?.focus();
  };

  const removeChatReference = (id: string) => {
    attachedRefsByPr.update((entries) => ({
      ...entries,
      [prId()]: (entries[prId()] ?? []).filter((ref) => ref.id !== id),
    }));
  };

  const saveDraftComment = (file: PrFile) => {
    const body = draftCommentText().trim();
    if (!body) return;
    const editingId = editingDraftId();
    if (editingId) {
      draftsByPr.update((entries) => ({
        ...entries,
        [prId()]: (entries[prId()] ?? []).map((item) => item.id === editingId ? { ...item, body } : item),
      }));
      clearSelection();
      return;
    }
    const sel = selection();
    if (!sel || sel.filePath !== file.path) return;
    const rangeLabel = formatRange(file, sel.startIndex, sel.endIndex);
    const nextDraft: PrDraftComment = {
      id: `draft-${++nextDraftId}`,
      filePath: file.path,
      afterLine: sel.endIndex,
      rangeLabel,
      body,
      queued: true,
    };
    draftsByPr.update((entries) => ({
      ...entries,
      [prId()]: [...(entries[prId()] ?? []), nextDraft],
    }));
    clearSelection();
  };

  const startEditDraft = (entry: PrDraftComment) => batch(() => {
    selection.set({ filePath: entry.filePath, startIndex: entry.afterLine, endIndex: entry.afterLine });
    editingDraftId.set(entry.id);
    draftCommentText.set(entry.body);
    composerOpen.set(true);
  });

  const toggleDraftQueued = (id: string) => {
    draftsByPr.update((entries) => ({
      ...entries,
      [prId()]: (entries[prId()] ?? []).map((item) => item.id === id ? { ...item, queued: !item.queued } : item),
    }));
  };

  const discardDraft = (id: string) => {
    draftsByPr.update((entries) => ({
      ...entries,
      [prId()]: (entries[prId()] ?? []).filter((item) => item.id !== id),
    }));
  };

  const postDrafts = (ids: string[], approve?: boolean) => {
    const toPost = prDrafts().filter((item) => ids.includes(item.id));
    if (toPost.length === 0) return;
    batch(() => {
      draftsByPr.update((entries) => ({
        ...entries,
        [prId()]: (entries[prId()] ?? []).filter((item) => !ids.includes(item.id)),
      }));
      postedByPr.update((entries) => {
        const byFile = { ...(entries[prId()] ?? {}) };
        for (const item of toPost) {
          const posted: PrComment = {
            id: `${prId()}/posted-${item.id}`,
            author: "Emruz Hossain",
            time: "just now",
            afterLine: item.afterLine,
            markdown: item.body,
          };
          byFile[item.filePath] = [...(byFile[item.filePath] ?? []), posted];
        }
        return { ...entries, [prId()]: byFile };
      });
      if (approve) props.onApprovePr?.();
    });
  };

  const messages = () => messagesByPr()[prId()] ?? [];

  const submitChat = (raw: string) => {
    const text = raw.trim();
    const refs = attachedRefs();
    if (!text && refs.length === 0) return;
    batch(() => {
      messagesByPr.update((entries) => ({
        ...entries,
        [prId()]: [
          ...(entries[prId()] ?? []),
          { author: "user", text: text || `Review ${refs.map((r) => r.label).join(", ")}`, refs: refs.length > 0 ? refs : undefined },
          { author: "assistant", text: `${props.item.subtitle ?? props.item.title}: ${props.item.detail}` },
        ],
      }));
      draft.set("");
      attachedRefsByPr.update((entries) => ({ ...entries, [prId()]: [] }));
    });
  };

  const showFilesPane = computed(() => windowSize().width >= 960);
  const showChat = computed(() => props.chatOpen && windowSize().width >= 1120);
  const showChatOverlay = computed(() => props.chatOpen && windowSize().width < 1120 && windowSize().width >= 680);

  return (
    <View accessibilityLabel="Pull request review" class="min-h-0 min-w-0 flex-1 bg-[#0a0a0c]">
      {() => queuedDrafts().length > 0 && (
        <View
          accessibilityLabel="Pending GitHub review bar"
          class="h-10 shrink-0 flex-row items-center gap-2 border-b border-[#3a3154] bg-[#161322] px-4"
        >
          <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] font-medium text-[#d8d2ea]">
            {queuedDrafts().length} {queuedDrafts().length === 1 ? "comment" : "comments"} queued in pending GitHub review (not posted yet).
          </Text>
          <Button
            accessibilityLabel="Submit Comment"
            onPress={() => postDrafts(queuedDrafts().map((d) => d.id))}
            class="h-7 shrink-0 items-center justify-center rounded-md border border-[#363642] bg-[#1a1a22] px-2.5 hover:bg-[#24242f] focus-visible:border-[#729ce3]"
          >
            <Text class="text-[11px] font-medium text-[#dcdce4]">Submit Comment</Text>
          </Button>
          <Button
            accessibilityLabel="Request Changes"
            onPress={() => postDrafts(queuedDrafts().map((d) => d.id))}
            class="h-7 shrink-0 items-center justify-center rounded-md border border-[#6e4e1e] bg-[#2a1f10] px-2.5 hover:bg-[#382914] focus-visible:border-[#edad48]"
          >
            <Text class="text-[11px] font-medium text-[#f2be5c]">Request Changes</Text>
          </Button>
          <Button
            accessibilityLabel="Approve & Submit"
            onPress={() => postDrafts(queuedDrafts().map((d) => d.id), true)}
            class="h-7 shrink-0 items-center justify-center rounded-md bg-[#2ea86f] px-3 hover:bg-[#38bc7e] focus-visible:border-[#74d6af]"
          >
            <Text class="text-[11px] font-semibold text-[#091c12]">Approve &amp; Submit</Text>
          </Button>
        </View>
      )}

      <View class="relative min-h-0 min-w-0 flex-1 flex-row">
        {() => showFilesPane() && (
          <View accessibilityLabel="PR changed files" class="w-[244px] shrink-0 border-r border-[#24242a] bg-[#0e0e12]">
            <View class="border-b border-[#222228] p-2">
              <View class="flex-row items-center rounded-lg border border-[#26262f] bg-[#111116] p-0.5">
                <Button
                  accessibilityLabel="PR files tab"
                  selected={sidebarTab() === "files"}
                  onPress={() => sidebarTab.set("files")}
                  class="h-6 flex-1 flex-row items-center justify-center gap-1 rounded-md hover:bg-[#191922] selected:bg-[#20202a]"
                >
                  <Text class={`text-[11px] font-medium ${sidebarTab() === "files" ? "text-[#efeff4]" : "text-[#838391]"}`}>Files</Text>
                  <Text class="font-mono text-[10px] text-[#7c7c8a]">{prData().files.length}</Text>
                </Button>
                <Button
                  accessibilityLabel="PR unresolved tab"
                  selected={sidebarTab() === "unresolved"}
                  onPress={() => sidebarTab.set("unresolved")}
                  class="h-6 flex-1 flex-row items-center justify-center gap-1 rounded-md hover:bg-[#191922] selected:bg-[#20202a]"
                >
                  <Text class={`text-[11px] font-medium ${sidebarTab() === "unresolved" ? "text-[#efeff4]" : "text-[#838391]"}`}>Unresolved</Text>
                  <Text class="rounded bg-[#382711] px-1 font-mono text-[10px] text-[#f2be5c]">{allUnresolved().length}</Text>
                </Button>
              </View>
            </View>

            {() => sidebarTab() === "files" ? (
              <>
                <View class="gap-1.5 border-b border-[#1d1d24] px-3 py-2">
                  <View class="flex-row items-center justify-between">
                    <Text class="text-[10.5px] text-[#7c7c8a]">Review progress</Text>
                    <Text class="font-mono text-[10.5px] text-[#8d8d9b]">{viewedCount()}/{prData().files.length} viewed</Text>
                  </View>
                  <View class="h-1 overflow-hidden rounded-full bg-[#1e1e26]">
                    <View
                      class="h-full rounded-full bg-[#44c797]"
                      style={{ width: `${prData().files.length > 0 ? Math.round((viewedCount() / prData().files.length) * 100) : 0}%` }}
                    />
                  </View>
                </View>
                <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-1 px-1.5 py-2">
                  {() => {
                    const repoKey = `${prId()}:repo:${prData().repo}`;
                    const repoOpen = !collapsedTreeNodes().has(repoKey);
                    return (
                      <View class="gap-0.5">
                        <View
                          role="button"
                          accessibilityLabel={`PR tree repo ${prData().repo}`}
                          accessibilityState={{ expanded: repoOpen }}
                          onPress={() => toggleTreeNode(repoKey)}
                          class="h-7 flex-row items-center gap-1 rounded-md border border-transparent px-1 hover:bg-[#17171e] focus-visible:border-[#729ce3]"
                        >
                          <Icon name={repoOpen ? "chevron" : "right"} size={10} color="#6d6d7b" />
                          <Icon name="folder" size={11} color="#7aa2f7" />
                          <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] font-semibold text-[#dedee6]">{prData().repo}</Text>
                          <Text class="font-mono text-[10px] text-[#58b78f]">{props.item.additions}</Text>
                          {props.item.deletions && <Text class="font-mono text-[10px] text-[#e16764]">{props.item.deletions.replace("−", "-")}</Text>}
                        </View>
                        {repoOpen && (
                          <View class="ml-2.5 gap-0.5 border-l border-[#1f1f26] pl-2">
                            {folderGroups().map(({ folder, files }) => {
                              const folderKey = `${prId()}:folder:${folder}`;
                              const folderOpen = !collapsedTreeNodes().has(folderKey);
                              return (
                                <View class="gap-0.5">
                                  <View
                                    role="button"
                                    accessibilityLabel={`PR tree folder ${folder}`}
                                    accessibilityState={{ expanded: folderOpen }}
                                    onPress={() => toggleTreeNode(folderKey)}
                                    class="h-7 flex-row items-center gap-1 rounded-md border border-transparent px-1 hover:bg-[#17171e] focus-visible:border-[#729ce3]"
                                  >
                                    <Icon name={folderOpen ? "chevron" : "right"} size={10} color="#686876" />
                                    <Icon name="folder" size={11} color="#767684" />
                                    <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#8d8d9c]">{folder}</Text>
                                  </View>
                                  {folderOpen && (
                                    <View class="ml-2 gap-0.5 border-l border-[#1f1f26] pl-1.5">
                                      {files.map((file) => {
                                        const active = () => selectedFilePath() === file.path;
                                        const viewed = () => viewedFiles().has(`${prId()}/${file.path}`);
                                        const unresolved = unresolvedInFile(file).length;
                                        const draftCount = draftsInFile(file).length;
                                        return (
                                          <Button
                                            accessibilityLabel={`PR file ${file.name}`}
                                            selected={active()}
                                            onPress={() => navigateToFile(file.path)}
                                            class="h-7 flex-row items-center gap-1 rounded-md border border-transparent px-1.5 hover:bg-[#17171e] selected:border-[#2b3857] selected:bg-[#171f31]"
                                          >
                                            <Icon name={viewed() ? "check" : "file"} size={11} color={viewed() ? "#58b78f" : active() ? "#7da5f8" : "#6c6c7a"} />
                                            <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-[10.5px] ${viewed()
                                              ? "text-[#757584] line-through"
                                              : active()
                                                ? "font-medium text-[#eaedf7]"
                                                : "text-[#9b9ba9]"}`}>
                                              {file.name}
                                            </Text>
                                            {draftCount > 0 && (
                                              <Text class="shrink-0 rounded bg-[#2a2142] px-1 font-mono text-[9.5px] text-[#bba7f7]">{draftCount}</Text>
                                            )}
                                            {unresolved > 0 && (
                                              <Text class="shrink-0 rounded bg-[#382711] px-1 font-mono text-[9.5px] text-[#f2be5c]">{unresolved}</Text>
                                            )}
                                            <Text class="shrink-0 font-mono text-[9.5px] text-[#58b78f]">+{file.additions}</Text>
                                            {file.deletions > 0 && <Text class="shrink-0 font-mono text-[9.5px] text-[#e16764]">-{file.deletions}</Text>}
                                          </Button>
                                        );
                                      })}
                                    </View>
                                  )}
                                </View>
                              );
                            })}
                          </View>
                        )}
                      </View>
                    );
                  }}
                </Scroll>
              </>
            ) : (
              <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-2 p-2">
                {allUnresolved().length > 0 ? allUnresolved().map(({ file, comment }) => (
                  <Button
                    accessibilityLabel={`Unresolved comment by ${comment.author}`}
                    selected={focusedCommentId() === comment.id}
                    onPress={() => navigateToComment(file.path, comment.id)}
                    class="gap-1 rounded-lg border border-[#5e441c] bg-[#1a150e] p-2 hover:bg-[#231b11] selected:border-[#eab044] selected:bg-[#261d10]"
                  >
                    <View class="flex-row items-center justify-between">
                      <Text class="text-[11px] font-semibold text-[#f0f0f5]">{comment.author}</Text>
                      <Text class="font-mono text-[9.5px] text-[#8d8d9b]">{comment.time}</Text>
                    </View>
                    <Text class="line-clamp-1 font-mono text-[10px] text-[#f2be5c]">{file.name}</Text>
                    <Text class="line-clamp-2 text-[11px] text-[#c8c4bc]">{comment.markdown.replace(/`/g, "")}</Text>
                  </Button>
                )) : (
                  <Text class="px-2 py-3 text-xs text-[#838391]">All review comments resolved.</Text>
                )}
              </Scroll>
            )}
          </View>
        )}

        <Scroll class="min-h-0 min-w-0 flex-1" scrollbar={false} contentClass="gap-3 p-3">
          {() => prData().files.map((file) => (
            <PrFileCard
              file={file}
              selected={() => selectedFilePath() === file.path}
              focusedCommentId={focusedCommentId}
              collapsed={() => collapsedFiles().has(`${prId()}/${file.path}`)}
              viewed={() => viewedFiles().has(`${prId()}/${file.path}`)}
              showingResolved={() => showResolvedFiles().has(`${prId()}/${file.path}`)}
              comments={() => fileComments(file)}
              unresolved={() => unresolvedInFile(file)}
              resolved={() => resolvedInFile(file)}
              drafts={() => draftsInFile(file)}
              selection={selection}
              composerOpen={composerOpen}
              editingDraftId={editingDraftId}
              draftCommentText={draftCommentText}
              firstUnresolvedId={() => allUnresolved()[0]?.comment.id}
              isCommentResolved={isCommentResolved}
              onCardRef={(node) => fileCardRefs.set(file.path, node)}
              onCardLayout={(node) => {
                if (pendingRevealFilePath === file.path) {
                  pendingRevealFilePath = undefined;
                  node.reveal({ vertical: "start", animated: false });
                }
              }}
              onCommentRef={(commentId, node) => commentRefs.set(commentId, node)}
              onCommentLayout={(commentId, node) => {
                if (pendingRevealCommentId === commentId) {
                  pendingRevealCommentId = undefined;
                  node.reveal({ vertical: "center", animated: false });
                }
              }}
              onToggleCollapse={() => toggleCollapseFile(file.path)}
              onToggleViewed={() => toggleViewed(file.path)}
              onToggleShowResolved={() => toggleShowResolved(file.path)}
              onPressRow={(rowIndex) => pressRow(file.path, rowIndex)}
              onClearSelection={clearSelection}
              onOpenComposer={() => composerOpen.set(true)}
              onDraftTextChange={(text) => draftCommentText.set(text)}
              onSaveDraft={() => saveDraftComment(file)}
              onEditDraft={startEditDraft}
              onToggleDraftQueued={toggleDraftQueued}
              onPostDraft={(id) => postDrafts([id])}
              onDiscardDraft={discardDraft}
              onAddReference={addChatReference}
              onResolve={(id) => {
                if (focusedCommentId() === id) focusedCommentId.set(undefined);
                props.onResolve(id);
              }}
            />
          ))}
        </Scroll>

        {() => (showChat() || showChatOverlay()) && (
          <View
            accessibilityLabel="PR Review Chat"
            class={`w-[304px] shrink-0 border-l border-[#24242a] bg-[#0e0e12] ${showChatOverlay() ? "absolute bottom-0 right-0 top-0 z-10 shadow-xl" : "min-h-0"}`}
          >
            <View class="h-9 shrink-0 flex-row items-center justify-between border-b border-[#24242a] px-3">
              <View class="flex-row items-center gap-1.5">
                <Icon name="spark" size={12} color="#a78bfa" />
                <Text class="text-[12px] font-semibold text-[#e6e6ee]">PR {prNumber()} Review Chat</Text>
              </View>
              <IconButton label="Close PR Review Chat" icon="right" size={12} class="h-6 w-6" onPress={props.onToggleChat} />
            </View>

            {() => messages().length > 0 ? (
              <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-2.5 p-3">
                {messages().map((entry) => (
                  <View class={`gap-1.5 rounded-xl border p-2.5 ${entry.author === "user" ? "border-[#2d2d38] bg-[#181822]" : "border-[#25252e] bg-[#121217]"}`}>
                    <Text class="text-[10.5px] font-semibold text-[#9a9aa8]">{entry.author === "user" ? "Emruz Hossain" : "Devcroft"}</Text>
                    {entry.refs && entry.refs.length > 0 && (
                      <View class="flex-row flex-wrap gap-1">
                        {entry.refs.map((ref) => (
                          <View class="flex-row items-center gap-1 rounded border border-[#31446e] bg-[#141d30] px-1.5 py-0.5">
                            <Icon name="code" size={10} color="#7aa2f7" />
                            <Text class="font-mono text-[10px] text-[#8eb6fc]">{ref.label}</Text>
                          </View>
                        ))}
                      </View>
                    )}
                    <Text class="text-[12px] leading-[18px] text-[#dcdce4]">{entry.text}</Text>
                  </View>
                ))}
              </Scroll>
            ) : (
              <View class="min-h-0 flex-1 items-center justify-center gap-3 px-6">
                <View class="h-9 w-9 items-center justify-center rounded-xl border border-[#3a3154] bg-[#1b1729]">
                  <Icon name="branch" size={16} color="#a78bfa" />
                </View>
                <Text class="text-center text-[13px] font-semibold text-[#ededf2]">PR {prNumber()} AI Review Session</Text>
                <Text class="text-center text-[11.5px] leading-[17px] text-[#838391]">
                  Fresh review session scoped to this pull request. Summarize the PR to start, or ask anything below to review changes and draft inline comments.
                </Text>
                <Button
                  accessibilityLabel="Summarize PR"
                  onPress={() => submitChat(`Summarize PR ${prNumber()}.`)}
                  class="mt-1 h-9 flex-row items-center justify-center gap-1.5 rounded-lg bg-[#ededf2] px-6 hover:bg-white focus-visible:border-[#729ce3]"
                >
                  <Icon name="spark" size={12} color="#16161c" />
                  <Text class="text-[12px] font-semibold text-[#141419]">Summarize PR</Text>
                </Button>
                <Text class="mt-1 font-mono text-[10px] text-[#6d6d7b]">
                  {prData().files.length} {prData().files.length === 1 ? "file" : "files"} · {allUnresolved().length} unresolved · {props.item.checkpoint ?? "d4e5f6a"}
                </Text>
              </View>
            )}

            <View class="shrink-0 gap-2 p-2.5">
              <View class="flex-row flex-wrap items-center gap-1.5">
                {["Review PR & draft line comments", "Check unresolved comments"].map((suggestion) => (
                  <Button
                    accessibilityLabel={suggestion}
                    onPress={() => { draft.set(suggestion); chatInput?.focus(); }}
                    class="h-6 flex-row items-center gap-1 rounded-md border border-[#292931] bg-[#141418] px-2 hover:bg-[#1e1e26]"
                  >
                    <Icon name="reply" size={10} color="#8a8a98" />
                    <Text class="text-[10.5px] text-[#a5a5b3]">{suggestion}</Text>
                  </Button>
                ))}
              </View>
              <View class="gap-2 rounded-xl border border-[#2d2d35] bg-[#141418] px-3 pb-2 pt-2">
                {() => attachedRefs().length > 0 && (
                  <View class="flex-row flex-wrap gap-1.5">
                    {attachedRefs().map((ref) => (
                      <View
                        accessibilityLabel={`Chat reference: ${ref.label}`}
                        class="max-w-full flex-row items-center gap-1.5 rounded-md border border-[#31446e] bg-[#141d30] px-2 py-1"
                      >
                        <Icon name="code" size={10} color="#7aa2f7" />
                        <Text class="min-w-0 shrink line-clamp-1 font-mono text-[10px] text-[#8eb6fc]">{ref.label}</Text>
                        <Button
                          accessibilityLabel={`Remove reference ${ref.label}`}
                          onPress={() => removeChatReference(ref.id)}
                          class="h-4 w-4 shrink-0 items-center justify-center rounded hover:bg-[#1e2c4a]"
                        >
                          <Icon name="close" size={9} color="#7aa2f7" />
                        </Button>
                      </View>
                    ))}
                  </View>
                )}
                <Input
                  ref={(node) => { chatInput = node; }}
                  class="h-8 text-[12px] text-[#ededf1] placeholder:text-[#7d7d8a]"
                  accessibilityLabel="PR review message"
                  placeholder="Ask about this PR or ask to review and draft comments..."
                  value={draft()}
                  onChange={({ value }) => draft.set(value)}
                  onSubmit={({ text }) => submitChat(text)}
                  multiline
                  submitBehavior="submit"
                />
                <View class="flex-row items-center justify-between gap-1.5">
                  <Button disabled accessibilityLabel="Attach file" class="h-6 w-6 items-center justify-center opacity-55">
                    <Icon name="clip" size={14} />
                  </Button>
                  <View class="min-w-0 flex-row items-center gap-1">
                    <WorkspaceModelPicker compact value={modelSelection()} onChange={(next) => modelSelection.set(next)} />
                    <Button
                      accessibilityLabel="Send contextual message"
                      disabled={!draft().trim() && attachedRefs().length === 0}
                      class="h-6 w-6 shrink-0 items-center justify-center rounded-full bg-[#e8e8ee] hover:bg-white disabled:opacity-65"
                      onPress={() => submitChat(draft())}
                    >
                      <Icon name="send" size={12} color="#1b1b21" />
                    </Button>
                  </View>
                </View>
              </View>
            </View>
          </View>
        )}
      </View>
    </View>
  );
}
