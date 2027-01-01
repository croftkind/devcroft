import { Image, type ImageAsset } from "nsh";
import audioSvg from "../assets/icons/files/audio.svg";
import cSvg from "../assets/icons/files/c.svg";
import changelogSvg from "../assets/icons/files/changelog.svg";
import consoleSvg from "../assets/icons/files/console.svg";
import cppSvg from "../assets/icons/files/cpp.svg";
import cssSvg from "../assets/icons/files/css.svg";
import dockerSvg from "../assets/icons/files/docker.svg";
import documentSvg from "../assets/icons/files/document.svg";
import gitSvg from "../assets/icons/files/git.svg";
import goModSvg from "../assets/icons/files/go-mod.svg";
import goSvg from "../assets/icons/files/go.svg";
import graphqlSvg from "../assets/icons/files/graphql.svg";
import haskellSvg from "../assets/icons/files/haskell.svg";
import htmlSvg from "../assets/icons/files/html.svg";
import imageSvg from "../assets/icons/files/image.svg";
import javaSvg from "../assets/icons/files/java.svg";
import javascriptSvg from "../assets/icons/files/javascript.svg";
import jsonSvg from "../assets/icons/files/json.svg";
import keySvg from "../assets/icons/files/key.svg";
import kotlinSvg from "../assets/icons/files/kotlin.svg";
import licenseSvg from "../assets/icons/files/license.svg";
import lockSvg from "../assets/icons/files/lock.svg";
import logSvg from "../assets/icons/files/log.svg";
import luaSvg from "../assets/icons/files/lua.svg";
import makefileSvg from "../assets/icons/files/makefile.svg";
import markdownSvg from "../assets/icons/files/markdown.svg";
import npmSvg from "../assets/icons/files/npm.svg";
import pdfSvg from "../assets/icons/files/pdf.svg";
import phpSvg from "../assets/icons/files/php.svg";
import protoSvg from "../assets/icons/files/proto.svg";
import pythonSvg from "../assets/icons/files/python.svg";
import reactSvg from "../assets/icons/files/react.svg";
import readmeSvg from "../assets/icons/files/readme.svg";
import rubySvg from "../assets/icons/files/ruby.svg";
import rustSvg from "../assets/icons/files/rust.svg";
import sassSvg from "../assets/icons/files/sass.svg";
import scalaSvg from "../assets/icons/files/scala.svg";
import svelteSvg from "../assets/icons/files/svelte.svg";
import swiftSvg from "../assets/icons/files/swift.svg";
import tomlSvg from "../assets/icons/files/toml.svg";
import typescriptDefSvg from "../assets/icons/files/typescript-def.svg";
import typescriptSvg from "../assets/icons/files/typescript.svg";
import videoSvg from "../assets/icons/files/video.svg";
import vueSvg from "../assets/icons/files/vue.svg";
import xmlSvg from "../assets/icons/files/xml.svg";
import yamlSvg from "../assets/icons/files/yaml.svg";
import zipSvg from "../assets/icons/files/zip.svg";

export type FileIconKind =
  | "audio"
  | "c"
  | "changelog"
  | "console"
  | "cpp"
  | "css"
  | "docker"
  | "document"
  | "git"
  | "go"
  | "go-mod"
  | "graphql"
  | "haskell"
  | "html"
  | "image"
  | "java"
  | "javascript"
  | "json"
  | "key"
  | "kotlin"
  | "license"
  | "lock"
  | "log"
  | "lua"
  | "makefile"
  | "markdown"
  | "npm"
  | "pdf"
  | "php"
  | "proto"
  | "python"
  | "react"
  | "readme"
  | "ruby"
  | "rust"
  | "sass"
  | "scala"
  | "svelte"
  | "swift"
  | "toml"
  | "typescript"
  | "typescript-def"
  | "video"
  | "vue"
  | "xml"
  | "yaml"
  | "zip";

const FILE_ICON_ASSETS: Record<FileIconKind, ImageAsset> = {
  audio: audioSvg,
  c: cSvg,
  changelog: changelogSvg,
  console: consoleSvg,
  cpp: cppSvg,
  css: cssSvg,
  docker: dockerSvg,
  document: documentSvg,
  git: gitSvg,
  go: goSvg,
  "go-mod": goModSvg,
  graphql: graphqlSvg,
  haskell: haskellSvg,
  html: htmlSvg,
  image: imageSvg,
  java: javaSvg,
  javascript: javascriptSvg,
  json: jsonSvg,
  key: keySvg,
  kotlin: kotlinSvg,
  license: licenseSvg,
  lock: lockSvg,
  log: logSvg,
  lua: luaSvg,
  makefile: makefileSvg,
  markdown: markdownSvg,
  npm: npmSvg,
  pdf: pdfSvg,
  php: phpSvg,
  proto: protoSvg,
  python: pythonSvg,
  react: reactSvg,
  readme: readmeSvg,
  ruby: rubySvg,
  rust: rustSvg,
  sass: sassSvg,
  scala: scalaSvg,
  svelte: svelteSvg,
  swift: swiftSvg,
  toml: tomlSvg,
  typescript: typescriptSvg,
  "typescript-def": typescriptDefSvg,
  video: videoSvg,
  vue: vueSvg,
  xml: xmlSvg,
  yaml: yamlSvg,
  zip: zipSvg,
};

export function classifyFileIcon(name: string): FileIconKind {
  const base = (name.trim().split(/[\\/]/).pop() ?? name.trim()).toLowerCase();

  if (base === "readme" || base.startsWith("readme.")) return "readme";
  if (base === "changelog" || base.startsWith("changelog.") || base === "changes.md" || base === "history.md") {
    return "changelog";
  }
  if (base === "license" || base.startsWith("license.") || base === "copying" || base.startsWith("copying.")) {
    return "license";
  }
  if (
    base === "dockerfile"
    || base.startsWith("dockerfile.")
    || base === ".dockerignore"
    || base.startsWith("docker-compose.")
    || base === "compose.yml"
    || base === "compose.yaml"
  ) {
    return "docker";
  }
  if (
    base === ".gitignore"
    || base === ".gitattributes"
    || base === ".gitmodules"
    || base === ".gitkeep"
    || base === ".gitconfig"
  ) {
    return "git";
  }
  if (base === "go.mod" || base === "go.sum" || base === "go.work") return "go-mod";
  if (base === "package.json" || base === ".npmrc" || base === ".nvmrc") return "npm";
  if (
    base.endsWith(".lock")
    || base === "package-lock.json"
    || base === "pnpm-lock.yaml"
    || base === "yarn.lock"
    || base === "bun.lockb"
  ) {
    return "lock";
  }
  if (base === "makefile" || base === "gnumakefile" || base === "cmakelists.txt" || base.endsWith(".mk")) {
    return "makefile";
  }
  if (base === "gemfile" || base === "rakefile") return "ruby";
  if (base === ".env" || base.startsWith(".env.")) return "key";
  if (base.endsWith(".d.ts") || base.endsWith(".d.mts") || base.endsWith(".d.cts")) {
    return "typescript-def";
  }

  const dot = base.lastIndexOf(".");
  const ext = dot >= 0 ? base.slice(dot + 1) : "";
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
    case "pyw":
      return "python";
    case "sh":
    case "bash":
    case "zsh":
    case "fish":
    case "ps1":
    case "bat":
    case "cmd":
      return "console";
    case "proto":
      return "proto";
    case "html":
    case "htm":
      return "html";
    case "xml":
    case "plist":
    case "xsl":
    case "xsd":
      return "xml";
    case "css":
    case "less":
      return "css";
    case "scss":
    case "sass":
      return "sass";
    case "c":
    case "h":
      return "c";
    case "cpp":
    case "cc":
    case "cxx":
    case "hpp":
    case "hh":
    case "hxx":
      return "cpp";
    case "java":
    case "jar":
    case "class":
      return "java";
    case "kt":
    case "kts":
      return "kotlin";
    case "swift":
      return "swift";
    case "rb":
    case "gemspec":
      return "ruby";
    case "php":
      return "php";
    case "lua":
      return "lua";
    case "scala":
    case "sc":
    case "sbt":
      return "scala";
    case "hs":
    case "lhs":
      return "haskell";
    case "vue":
      return "vue";
    case "svelte":
      return "svelte";
    case "graphql":
    case "gql":
      return "graphql";
    case "pdf":
      return "pdf";
    case "log":
      return "log";
    case "pem":
    case "key":
    case "pub":
    case "crt":
    case "cer":
      return "key";
    case "png":
    case "jpg":
    case "jpeg":
    case "gif":
    case "webp":
    case "svg":
    case "ico":
    case "bmp":
    case "avif":
    case "heic":
      return "image";
    case "mp3":
    case "wav":
    case "ogg":
    case "flac":
    case "aac":
    case "m4a":
      return "audio";
    case "mp4":
    case "mov":
    case "webm":
    case "mkv":
    case "avi":
    case "m4v":
      return "video";
    case "zip":
    case "tar":
    case "gz":
    case "tgz":
    case "bz2":
    case "xz":
    case "7z":
    case "rar":
    case "zst":
      return "zip";
    default:
      return "document";
  }
}

export function FileLanguageIcon(props: { name: string; size?: number }) {
  return <FileIcon kind={classifyFileIcon(props.name)} size={props.size} />;
}

export function FileIcon(props: { kind: FileIconKind; size?: number }) {
  const size = () => props.size ?? 14;
  return (
    <Image
      testID={`file-icon-${props.kind}`}
      src={FILE_ICON_ASSETS[props.kind]}
      accessibilityElementsHidden
      style={{ width: size(), height: size(), objectFit: "contain", flexShrink: 0 }}
    />
  );
}
