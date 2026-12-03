import { Canvas, Path2D } from "nsh";

type FileIconKind =
  | "rust"
  | "react"
  | "typescript"
  | "javascript"
  | "json"
  | "toml"
  | "lock"
  | "git"
  | "readme"
  | "markdown"
  | "license"
  | "yaml"
  | "go"
  | "python"
  | "shell"
  | "proto"
  | "sql"
  | "html"
  | "css"
  | "docker"
  | "image"
  | "config"
  | "file";

export function classifyFileIcon(name: string): FileIconKind {
  const lower = name.trim().toLowerCase();

  if (lower === "readme" || lower.startsWith("readme.")) return "readme";
  if (lower === "license" || lower.startsWith("license.") || lower === "copying" || lower.startsWith("copying.")) {
    return "license";
  }
  if (lower === "dockerfile" || lower.startsWith("dockerfile.") || lower === ".dockerignore" || lower.startsWith("docker-compose.")) {
    return "docker";
  }
  if (
    lower === ".gitignore"
    || lower === ".gitattributes"
    || lower === ".gitmodules"
    || lower === ".gitkeep"
    || lower === ".gitconfig"
  ) {
    return "git";
  }
  if (
    lower.endsWith(".lock")
    || lower === "package-lock.json"
    || lower === "pnpm-lock.yaml"
    || lower === "yarn.lock"
    || lower === "bun.lockb"
  ) {
    return "lock";
  }
  if (lower.startsWith(".env") || lower === "makefile" || lower === ".editorconfig") {
    return "config";
  }

  const dot = lower.lastIndexOf(".");
  const ext = dot >= 0 ? lower.slice(dot + 1) : "";
  switch (ext) {
    case "rs":
      return "rust";
    case "tsx":
    case "jsx":
      return "react";
    case "ts":
    case "mts":
    case "cts":
      return "typescript";
    case "js":
    case "mjs":
    case "cjs":
      return "javascript";
    case "json":
    case "jsonc":
    case "json5":
      return "json";
    case "toml":
      return "toml";
    case "md":
    case "mdx":
      return "markdown";
    case "yml":
    case "yaml":
      return "yaml";
    case "go":
      return "go";
    case "py":
    case "pyi":
      return "python";
    case "sh":
    case "bash":
    case "zsh":
    case "fish":
      return "shell";
    case "proto":
      return "proto";
    case "sql":
      return "sql";
    case "html":
    case "htm":
    case "xml":
      return "html";
    case "css":
    case "scss":
    case "sass":
    case "less":
      return "css";
    case "png":
    case "jpg":
    case "jpeg":
    case "gif":
    case "webp":
    case "svg":
    case "ico":
      return "image";
    default:
      return "file";
  }
}

export function FileLanguageIcon(props: { name: string; size?: number }) {
  const size = props.size ?? 14;
  return (
    <Canvas
      accessibilityElementsHidden
      style={{ width: size, height: size, flexShrink: 0 }}
      draw={(ctx, bounds) => {
        const kind = classifyFileIcon(props.name);
        const scale = bounds.width / 24;
        ctx.scale(scale, scale);
        ctx.lineCap = "round";
        ctx.lineJoin = "round";

        switch (kind) {
          case "rust": {
            // Orange Rust gear + inner ring
            ctx.strokeStyle = "#e35d3b";
            ctx.lineWidth = 2;
            ctx.stroke(new Path2D("M12 3v2.2M12 18.8V21M3 12h2.2M18.8 12H21M5.6 5.6l1.6 1.6M16.8 16.8l1.6 1.6M18.4 5.6l-1.6 1.6M7.2 16.8l-1.6 1.6"));
            ctx.lineWidth = 2.1;
            ctx.stroke(new Path2D("M17.5 12a5.5 5.5 0 1 1-11 0 5.5 5.5 0 0 1 11 0Z"));
            ctx.fillStyle = "#e35d3b";
            ctx.fill(new Path2D("M14.2 12a2.2 2.2 0 1 1-4.4 0 2.2 2.2 0 0 1 4.4 0Z"));
            break;
          }
          case "react": {
            // Cyan React atom
            ctx.strokeStyle = "#4fc3f7";
            ctx.lineWidth = 1.6;
            ctx.stroke(new Path2D("M12 7.2c5.3 0 9.6 2.15 9.6 4.8s-4.3 4.8-9.6 4.8-9.6-2.15-9.6-4.8 4.3-4.8 9.6-4.8Z"));
            ctx.save();
            ctx.translate(12, 12);
            ctx.rotate(Math.PI / 3);
            ctx.translate(-12, -12);
            ctx.stroke(new Path2D("M12 7.2c5.3 0 9.6 2.15 9.6 4.8s-4.3 4.8-9.6 4.8-9.6-2.15-9.6-4.8 4.3-4.8 9.6-4.8Z"));
            ctx.restore();
            ctx.save();
            ctx.translate(12, 12);
            ctx.rotate(-Math.PI / 3);
            ctx.translate(-12, -12);
            ctx.stroke(new Path2D("M12 7.2c5.3 0 9.6 2.15 9.6 4.8s-4.3 4.8-9.6 4.8-9.6-2.15-9.6-4.8 4.3-4.8 9.6-4.8Z"));
            ctx.restore();
            ctx.fillStyle = "#4fc3f7";
            ctx.fill(new Path2D("M14 12a2 2 0 1 1-4 0 2 2 0 0 1 4 0Z"));
            break;
          }
          case "typescript": {
            // Blue TS square badge
            ctx.fillStyle = "#3178c6";
            ctx.fill(new Path2D("M4 3h16a1 1 0 0 1 1 1v16a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1Z"));
            ctx.strokeStyle = "#ffffff";
            ctx.lineWidth = 2;
            ctx.stroke(new Path2D("M6.5 11.5h5M9 11.5v6.5 M18 12.2c-.5-.6-1.4-.9-2.3-.9-1.2 0-2 .6-2 1.5 0 2 4.3 1.2 4.3 3.4 0 1.1-.9 1.8-2.3 1.8-1 0-1.9-.3-2.4-.9"));
            break;
          }
          case "javascript": {
            // Yellow JS square badge
            ctx.fillStyle = "#f0db4f";
            ctx.fill(new Path2D("M4 3h16a1 1 0 0 1 1 1v16a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1Z"));
            ctx.strokeStyle = "#1c1c1e";
            ctx.lineWidth = 2;
            ctx.stroke(new Path2D("M10.5 11.5v5.2c0 1.1-.7 1.6-1.8 1.6-.7 0-1.3-.3-1.7-.7 M18 12.2c-.5-.6-1.4-.9-2.2-.9-1.2 0-2 .6-2 1.5 0 2 4.2 1.2 4.2 3.4 0 1.1-.9 1.8-2.2 1.8-1 0-1.8-.3-2.3-.9"));
            break;
          }
          case "json": {
            // Yellow {} braces
            ctx.strokeStyle = "#f5c542";
            ctx.lineWidth = 2.1;
            ctx.stroke(new Path2D("M9 5c-1.7 0-2.5.9-2.5 2.5v2.2c0 1.1-.7 2-2 2.3 1.3.3 2 1.2 2 2.3v2.2c0 1.6.8 2.5 2.5 2.5 M15 5c1.7 0 2.5.9 2.5 2.5v2.2c0 1.1.7 2 2 2.3-1.3.3-2 1.2-2 2.3v2.2c0 1.6-.8 2.5-2.5 2.5"));
            break;
          }
          case "toml": {
            // Red brackets + white T
            ctx.strokeStyle = "#e05d44";
            ctx.lineWidth = 2.1;
            ctx.stroke(new Path2D("M7 5H4v14h3 M17 5h3v14h-3"));
            ctx.strokeStyle = "#e5e5ee";
            ctx.lineWidth = 2.1;
            ctx.stroke(new Path2D("M8.5 8.5h7 M12 8.5v8.5"));
            break;
          }
          case "lock": {
            // Yellow padlock
            ctx.strokeStyle = "#f0c43c";
            ctx.lineWidth = 2.1;
            ctx.stroke(new Path2D("M8.5 10V7.5a3.5 3.5 0 0 1 7 0V10"));
            ctx.fillStyle = "#f0c43c";
            ctx.fill(new Path2D("M6 10h12a1.5 1.5 0 0 1 1.5 1.5v8A1.5 1.5 0 0 1 18 21H6a1.5 1.5 0 0 1-1.5-1.5v-8A1.5 1.5 0 0 1 6 10Z"));
            ctx.fillStyle = "#18181d";
            ctx.fill(new Path2D("M13.2 15a1.2 1.2 0 1 1-2.4 0 1.2 1.2 0 0 1 2.4 0Z"));
            break;
          }
          case "git": {
            // Orange Git diamond
            ctx.fillStyle = "#f05033";
            ctx.fill(new Path2D("M12 2.5 21.5 12 12 21.5 2.5 12Z"));
            ctx.strokeStyle = "#141418";
            ctx.lineWidth = 1.8;
            ctx.stroke(new Path2D("M10 7.5v9 M10 10.5l4.2 3.2"));
            ctx.fillStyle = "#141418";
            ctx.fill(new Path2D("M11.6 10a1.6 1.6 0 1 1-3.2 0 1.6 1.6 0 0 1 3.2 0Z M11.6 16a1.6 1.6 0 1 1-3.2 0 1.6 1.6 0 0 1 3.2 0Z M15.8 14a1.6 1.6 0 1 1-3.2 0 1.6 1.6 0 0 1 3.2 0Z"));
            break;
          }
          case "readme": {
            // Blue info circle
            ctx.fillStyle = "#42a5f5";
            ctx.fill(new Path2D("M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0Z"));
            ctx.strokeStyle = "#0e1520";
            ctx.lineWidth = 2.2;
            ctx.stroke(new Path2D("M12 11v5.5 M12 7.6v.4"));
            break;
          }
          case "markdown": {
            // Blue M + down arrow
            ctx.strokeStyle = "#519aba";
            ctx.lineWidth = 2;
            ctx.stroke(new Path2D("M3.5 16V8l3.5 4.2L10.5 8v8 M17.5 8v8m-2.5-2.5L17.5 16l2.5-2.5"));
            break;
          }
          case "license": {
            // Orange ribbon/badge
            ctx.strokeStyle = "#e67e22";
            ctx.lineWidth = 2;
            ctx.stroke(new Path2D("M17 9a5 5 0 1 1-10 0 5 5 0 0 1 10 0Z M9 13.2 7.5 21l4.5-2.3L16.5 21 15 13.2"));
            break;
          }
          case "yaml": {
            // Red/coral YAML bars
            ctx.strokeStyle = "#e06c75";
            ctx.lineWidth = 2.1;
            ctx.stroke(new Path2D("M4 7h6 M13 7h7 M7 12h13 M7 17h9"));
            break;
          }
          case "go": {
            // Cyan Go badge
            ctx.strokeStyle = "#00add8";
            ctx.lineWidth = 2.1;
            ctx.stroke(new Path2D("M10.5 9.2A3.6 3.6 0 0 0 4 11.8v.4a3.6 3.6 0 0 0 6.5 1.8V12H8 M20 12a3.3 3.3 0 1 1-6.6 0 3.3 3.3 0 0 1 6.6 0Z"));
            break;
          }
          case "python": {
            // Blue & yellow Python snakes
            ctx.fillStyle = "#4b8bbe";
            ctx.fill(new Path2D("M12 3c-3 0-3 1.4-3 1.4V7h6v1H7.2S4 7.7 4 12s2.8 4 2.8 4H9v-2.2s-.1-2.8 2.8-2.8h4.4s2.3 0 2.3-2.2V5.2S18.8 3 12 3Z"));
            ctx.fillStyle = "#ffd43b";
            ctx.fill(new Path2D("M12 21c3 0 3-1.4 3-1.4V17H9v-1h7.8s3.2.3 3.2-4-2.8-4-2.8-4H15v2.2s.1 2.8-2.8 2.8H7.8s-2.3 0-2.3 2.2v3.6S5.2 21 12 21Z"));
            break;
          }
          case "shell": {
            // Green terminal prompt >_
            ctx.strokeStyle = "#89e051";
            ctx.lineWidth = 2.1;
            ctx.stroke(new Path2D("M4.5 7.5 10 12l-5.5 4.5 M12 16.5h7.5"));
            break;
          }
          case "proto": {
            // Green protobuf nodes
            ctx.strokeStyle = "#52b788";
            ctx.lineWidth = 2;
            ctx.stroke(new Path2D("M6 6h12v12H6Z M10 10h4v4h-4Z M12 3v3 M12 18v3 M3 12h3 M18 12h3"));
            break;
          }
          case "sql": {
            // Blue database cylinder
            ctx.strokeStyle = "#569cd6";
            ctx.lineWidth = 1.9;
            ctx.stroke(new Path2D("M19 6.5c0 1.4-3.1 2.5-7 2.5S5 7.9 5 6.5 8.1 4 12 4s7 1.1 7 2.5Z M5 6.5v11C5 18.9 8.1 20 12 20s7-1.1 7-2.5v-11 M5 12c0 1.4 3.1 2.5 7 2.5s7-1.1 7-2.5"));
            break;
          }
          case "html": {
            // Orange <>
            ctx.strokeStyle = "#e44d26";
            ctx.lineWidth = 2.1;
            ctx.stroke(new Path2D("M8.5 7 3.5 12l5 5 M15.5 7l5 5-5 5 M13.5 5.5l-3 13"));
            break;
          }
          case "css": {
            // Blue #
            ctx.strokeStyle = "#42a5f5";
            ctx.lineWidth = 2.1;
            ctx.stroke(new Path2D("M5 9h14 M4 15h14 M10 4 8 20 M16 4l-2 16"));
            break;
          }
          case "docker": {
            // Blue container grid
            ctx.strokeStyle = "#2496ed";
            ctx.lineWidth = 1.9;
            ctx.stroke(new Path2D("M3 13h18c-.6 4-3.2 6-8.2 6-5.2 0-9.2-2.2-9.8-6Z M6 9h3v3H6Z M10 9h3v3h-3Z M14 9h3v3h-3Z M10 5h3v3h-3Z"));
            break;
          }
          case "image": {
            // Purple image frame
            ctx.strokeStyle = "#a585f6";
            ctx.lineWidth = 1.9;
            ctx.stroke(new Path2D("M4 5h16v14H4Z M4 15.5l4.5-4.5 3.5 3.5 3-3 5 4.5"));
            ctx.fillStyle = "#a585f6";
            ctx.fill(new Path2D("M10 9.2a1.3 1.3 0 1 1-2.6 0 1.3 1.3 0 0 1 2.6 0Z"));
            break;
          }
          case "config": {
            // Green-gray config sliders
            ctx.strokeStyle = "#8bc34a";
            ctx.lineWidth = 1.9;
            ctx.stroke(new Path2D("M4 7h16 M4 12h16 M4 17h16"));
            ctx.fillStyle = "#8bc34a";
            ctx.fill(new Path2D("M10.5 7a2 2 0 1 1-4 0 2 2 0 0 1 4 0Z M17.5 12a2 2 0 1 1-4 0 2 2 0 0 1 4 0Z M12.5 17a2 2 0 1 1-4 0 2 2 0 0 1 4 0Z"));
            break;
          }
          default: {
            // Crisp default document icon
            ctx.strokeStyle = "#858594";
            ctx.lineWidth = 1.8;
            ctx.stroke(new Path2D("M5 3h9l5 5v13H5Z M14 3v5h5 M8 13h8 M8 17h6"));
            break;
          }
        }
      }}
    />
  );
}
