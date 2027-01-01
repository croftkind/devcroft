import { MenuButton } from "../ui";
import { Image, Scroll, View, effect, signal } from "nsh";
import { DiffView } from "nsh/base";
import { ContentHost, type ArtifactBodyDto, type ArtifactRevisionDto } from "devcroft/native";
import { Text, scaleFont } from "./fontScale";
import { Icon, toolbarButtonClass } from "./workspaceUI";

function manifestChanges(before: ArtifactBodyDto, after: ArtifactBodyDto) {
  const old = new Map(before.assets.map(asset => [asset.path, asset]));
  const next = new Map(after.assets.map(asset => [asset.path, asset]));
  const describe = (asset: ArtifactBodyDto["assets"][number]) => `${asset.mimeType} · ${asset.sizeBytes} B`;
  const changes: string[] = [];
  for (const [path, asset] of old) {
    const current = next.get(path);
    if (!current) changes.push(`Removed ${path} · ${describe(asset)}`);
    else if (asset.sha256 !== current.sha256 || describe(asset) !== describe(current)) {
      changes.push(`Modified ${path} · ${describe(asset)} → ${describe(current)}`);
    }
  }
  for (const [path, asset] of next) {
    if (!old.has(path)) changes.push(`Added ${path} · ${describe(asset)}`);
  }
  return changes;
}

export function ArtifactDiff(props: { workspaceId: string; body: ArtifactBodyDto; history: ArtifactRevisionDto[] }) {
  const current = props.body;
  const base = signal(current.rev > 1 ? current.rev - 1 : 2);
  const before = signal<ArtifactBodyDto>();
  const error = signal("");
  effect(() => {
    let active = true;
    before.set(undefined);
    error.set("");
    void ContentHost.getArtifact({ workspaceId: props.workspaceId, artifactId: current.artifact.artifactId, rev: base() }).then(
      value => { if (active) before.set(value); },
      reason => { if (active) error.set(String(reason)); },
    );
    return () => { active = false; };
  });
  return <View class="min-h-0 flex-1">
    <View class="flex-row items-center gap-2 border-b border-dev-divider px-3 py-2">
      <MenuButton accessibilityLabel="Compare with revision" class={toolbarButtonClass}
        items={props.history.filter(item => item.rev !== current.rev).map(item => ({
          id: String(item.rev), label: `Revision ${item.rev}`, checked: item.rev === base(),
        }))} onSelect={({ id }) => base.set(Number(id))}>
        <Text class="text-xs text-dev-body">Compare v{base()}</Text>
        <Icon name="chevron" size={11} />
      </MenuButton>
      <Text class="text-xs text-dev-caption">→ v{current.rev}</Text>
    </View>
    {() => {
      const old = before();
      if (!old) return <Text class="p-3 text-xs text-dev-body">{error() || "Loading comparison…"}</Text>;
      const changes = manifestChanges(old, current);
      return <>
        {!!changes.length && <Scroll class="max-h-32 shrink-0" contentClass="gap-1 px-3 py-2">
          {changes.map(change => <Text class="text-xs text-dev-body">{change}</Text>)}
        </Scroll>}
        {current.artifact.mimeType.startsWith("image/") ? (
          <View class="min-h-0 flex-1 flex-row gap-2 p-2">
            {[old, current].map(body => <View class="min-w-0 flex-1">
              <Text class="text-xs text-dev-caption">v{body.rev} · {body.sizeBytes} B</Text>
              <Image class="min-h-0 flex-1 object-contain" src={body.content} accessibilityLabel={body.title} />
            </View>)}
          </View>
        ) : <DiffView accessibilityLabel="Artifact body diff" class="min-h-0 flex-1" softWrap fontSize={scaleFont(12)}
          language={current.artifact.mimeType === "text/markdown" ? "markdown" : "html"}
          oldValue={old.content} newValue={current.content} />}
      </>;
    }}
  </View>;
}
