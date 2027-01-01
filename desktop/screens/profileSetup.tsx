import { signal, type Signal } from "nsh";
import { type ProfileDto } from "devcroft/native";
import { defaultNetworkAccessForProvider, defaultProviderConfig, formatMcpArgsText, parseMcpArgsText, type ApprovalPolicyId, type CacheTtl, type ProviderKindId } from "./workspaceModels";

export type EditableMcpServer = {
  id: string;
  name: Signal<string>;
  enabled: Signal<boolean>;
  transport: Signal<"stdio" | "http">;
  command: Signal<string>;
  argsText: Signal<string>;
  url: Signal<string>;
  envText: Signal<string>;
};

let nextEditableMcpSeq = 1;
export function makeEditableMcpServer(partial?: {
  name?: string;
  enabled?: boolean;
  transport?: "stdio" | "http";
  command?: string;
  argsText?: string;
  url?: string;
  envText?: string;
}): EditableMcpServer {
  return {
    id: `mcp-${nextEditableMcpSeq++}`,
    name: signal(partial?.name ?? ""),
    enabled: signal(partial?.enabled ?? true),
    transport: signal(partial?.transport ?? "stdio"),
    command: signal(partial?.command ?? ""),
    argsText: signal(partial?.argsText ?? ""),
    url: signal(partial?.url ?? ""),
    envText: signal(partial?.envText ?? ""),
  };
}

export function parseMcpServersJson(raw?: string): EditableMcpServer[] {
  if (!raw || !raw.trim()) return [];
  try {
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter((item): item is Record<string, unknown> => Boolean(item && typeof item === "object"))
      .map((item) => {
        const isHttp = typeof item.url === "string" && item.url.trim().length > 0;
        const kvObj = (isHttp ? item.http_headers : item.env) as Record<string, unknown> | undefined;
        const envText = kvObj && typeof kvObj === "object"
          ? Object.entries(kvObj)
              .map(([k, v]) => `${k}=${String(v ?? "")}`)
              .join("\n")
          : "";
        return makeEditableMcpServer({
          name: typeof item.name === "string" ? item.name : "",
          enabled: item.enabled !== false,
          transport: isHttp ? "http" : "stdio",
          command: typeof item.command === "string" ? item.command : "",
          argsText: Array.isArray(item.args) ? formatMcpArgsText(item.args.map(String)) : "",
          url: typeof item.url === "string" ? item.url : "",
          envText,
        });
      });
  } catch {
    return [];
  }
}

export function serializeMcpServersJson(servers: EditableMcpServer[]): string {
  const payload = servers
    .filter((s) => s.name().trim().length > 0 || s.command().trim().length > 0 || s.url().trim().length > 0)
    .map((s) => {
      const kv: Record<string, string> = {};
      for (const line of s.envText().split(/\r?\n/)) {
        const trimmed = line.trim();
        if (!trimmed) continue;
        const eq = trimmed.indexOf("=");
        if (eq > 0) {
          kv[trimmed.slice(0, eq).trim()] = trimmed.slice(eq + 1).trim();
        }
      }
      if (s.transport() === "http") {
        return {
          name: s.name().trim(),
          enabled: s.enabled(),
          url: s.url().trim(),
          http_headers: kv,
        };
      }
      const args = parseMcpArgsText(s.argsText());
      return {
        name: s.name().trim(),
        enabled: s.enabled(),
        command: s.command().trim(),
        args,
        env: kv,
      };
    });
  return JSON.stringify(payload);
}

export type EditableInstance = {
  providerInstanceId: string;
  provider: ProviderKindId;
  displayName: string;
  defaultModel: string;
  defaultEffort: string;
  approvalPolicy: ApprovalPolicyId;
  networkAccess: boolean;
  cacheTtl: CacheTtl;
  extraConfig: Record<string, unknown>;
};

export type GitHubConfigMode = "default" | "managed" | "custom";
export const githubConfigOptions = [
  { value: "default", title: "Use existing GitHub CLI sign-in" },
  { value: "managed", title: "Use a separate sign-in" },
  { value: "custom", title: "Use a custom config folder" },
];

export function githubConfigMode(profile: ProfileDto): GitHubConfigMode {
  return profile.useManagedGithubConfig ? "managed" : profile.ghConfigDir ? "custom" : "default";
}

export function makeInstance(kind: ProviderKindId): EditableInstance {
  const { displayName, defaultModel, defaultEffort } = defaultProviderConfig(kind);
  return {
    providerInstanceId: "",
    provider: kind,
    displayName,
    defaultModel,
    defaultEffort,
    approvalPolicy: "on-request",
    networkAccess: defaultNetworkAccessForProvider(kind),
    cacheTtl: "auto",
    extraConfig: {},
  };
}
