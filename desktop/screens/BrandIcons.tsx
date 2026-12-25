import { Image, type ImageAsset } from "nsh";
import devcroftIcon from "../assets/icons/devcroft.png";
import agyIcon from "../assets/icons/agy.svg";
import claudeIcon from "../assets/icons/claude.svg";
import codexIcon from "../assets/icons/codex.svg";
import ompIcon from "../assets/icons/omp.svg";
import opencodeIcon from "../assets/icons/opencode.svg";
import neovimIcon from "../assets/icons/neovim.png";
import vscodeIcon from "../assets/icons/vscode.png";
import zedIcon from "../assets/icons/zed.png";
import { providerMeta } from "./workspaceModels";
import { Icon, StatusDot } from "./workspaceUI";

const PROVIDER_ICONS: Record<string, ImageAsset> = {
  antigravity: agyIcon,
  agy: agyIcon,
  claude: claudeIcon,
  codex: codexIcon,
  omp: ompIcon,
  opencode: opencodeIcon,
};

export function providerIconAsset(provider: string | undefined): ImageAsset | undefined {
  if (!provider) return undefined;
  return PROVIDER_ICONS[provider.trim().toLowerCase()];
}

export function editorIconAsset(editor: string | undefined): ImageAsset | undefined {
  if (!editor) return undefined;
  const lower = editor.trim().toLowerCase();
  const base = lower.split("/").pop() ?? lower;
  if (lower === "vs code" || base === "vscode" || base === "code" || base === "visual studio code") {
    return vscodeIcon;
  }
  if (base === "zed") return zedIcon;
  if (base === "neovim" || base === "nvim") return neovimIcon;
  if (base === "devcroft" || base === "devcroft next" || base === "built-in") return devcroftIcon;
  return undefined;
}

export function AppLogo(props: { size?: number }) {
  const size = () => props.size ?? 24;
  return (
    <Image
      src={devcroftIcon}
      accessibilityElementsHidden
      style={{
        width: size(),
        height: size(),
        borderRadius: Math.max(4, Math.round(size() * 0.22)),
        borderCurve: "continuous",
        objectFit: "cover",
        flexShrink: 0,
      }}
    />
  );
}

export function ProviderIcon(props: { provider: string; size?: number }) {
  const size = () => props.size ?? 14;
  return (
    <>
      {() => {
        const asset = providerIconAsset(props.provider);
        if (!asset) {
          return <StatusDot color={providerMeta(props.provider).color} />;
        }
        const s = size();
        const rounded = props.provider.trim().toLowerCase() === "codex";
        return (
          <Image
            src={asset}
            accessibilityElementsHidden
            style={{
              width: s,
              height: s,
              borderRadius: rounded ? Math.max(2, Math.round(s * 0.2)) : 0,
              objectFit: "contain",
              flexShrink: 0,
            }}
          />
        );
      }}
    </>
  );
}

export function EditorIcon(props: {
  editor: string;
  size?: number;
  fallbackColor?: string;
}) {
  const size = () => props.size ?? 14;
  return (
    <>
      {() => {
        const s = size();
        const asset = editorIconAsset(props.editor);
        if (!asset) {
          if (!props.fallbackColor) return null;
          return <Icon name="externalLink" size={Math.max(11, s - 2)} color={props.fallbackColor} />;
        }
        const isDevcroft = asset === devcroftIcon;
        return (
          <Image
            src={asset}
            accessibilityElementsHidden
            style={{
              width: s,
              height: s,
              borderRadius: isDevcroft ? Math.max(3, Math.round(s * 0.22)) : 0,
              objectFit: "contain",
              flexShrink: 0,
            }}
          />
        );
      }}
    </>
  );
}
