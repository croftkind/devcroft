import { computed, Scroll, View, signal, type ScrollEvent, type ScrollRef, type ViewRef } from "nsh";
import type { TextViewDocument } from "nsh/base";
import { Button } from "../ui";
import { Text, TextView } from "./fontScale";
import type { ArtifactBodyDto } from "devcroft/native";
import { AttachmentImage, MermaidDiagram, mermaidExtension, type PreviewImage } from "./RichMessage";
import { ImagePreview } from "./ImagePreview";
import { Tooltip } from "../ui/Overlay";
import { Icon } from "./workspaceUI";

type Heading = { title: string; level: number };
type Section = { document: TextViewDocument; heading?: Heading };

const outlineWidth = 224;
const minimumReadingWidth = 404;

function parsePreview(markdown: string, artifact = false) {
  return TextView.parse(markdown, { html: false, images: artifact }, artifact ? mermaidExtension : []);
}

export function markdownSections(parsed: TextViewDocument): Section[] {
  const sections: Section[] = [];
  let section: Section = { document: { blocks: [] } };
  for (const block of parsed.blocks) {
    if (block.type === "heading") {
      const title = TextView.plainText({ blocks: [block] }).replace(/\s+/g, " ").trim();
      if (title) {
        if (section.document.blocks.length) sections.push(section);
        section = { heading: { title, level: block.level }, document: { blocks: [] } };
      }
    }
    section.document.blocks.push(block);
  }
  section.document.footnotes = parsed.footnotes;
  sections.push(section);
  return sections;
}

interface PreviewProps {
  markdown: string;
  artifact?: ArtifactBodyDto;
  workspaceId?: string;
  scrollRef?: (node: ScrollRef | undefined) => void;
  onScroll?: (y: number) => void;
  onSelection?: (text: string, start: number | null, rendered: string) => void;
}

export function MarkdownPreview(props: PreviewProps) {
  return <>{() => {
    const parsed = parsePreview(props.markdown, !!props.artifact);
    const rendered = props.onSelection ? TextView.plainText(parsed) : "";
    return <MarkdownDocument sections={markdownSections(parsed)} rendered={rendered} preview={props} />;
  }}</>;
}

function MarkdownDocument(props: { sections: Section[]; rendered: string; preview: PreviewProps }) {
  const sections = props.sections;
  const headings = sections.flatMap(({ heading }, index) => heading ? [{ ...heading, index }] : []);
  // Selection offsets reported by each TextView are local to its section.
  const offsets: number[] = [];
  if (props.preview.onSelection) {
    const full = props.rendered;
    let cursor = 0;
    for (const { document } of sections) {
      const text = TextView.plainText(document);
      const start = full.indexOf(text, cursor);
      offsets.push(start);
      if (start >= 0) cursor = start + text.length;
    }
  }
  const artifact = props.preview.artifact;
  const preview = signal<PreviewImage>();
  const openPreview = (value: PreviewImage) => preview.set(value);
  const prefix = artifact ? `devcroft:artifact/${artifact.artifact.artifactId}/${artifact.rev}/` : "";
  const images = new Set(artifact?.assets.filter(asset => asset.mimeType.startsWith("image/")).map(asset => asset.path));
  if (artifact && headings[0]?.level === 1 && headings.slice(1).every((heading) => heading.level > 1)) {
    headings.shift();
  }
  const firstHeading = headings[0]?.index;
  const firstLevel = headings.reduce((level, heading) => Math.min(level, heading.level), 6);
  const wide = signal(true);
  const outlineOpen = signal(false);
  const currentHeading = signal(firstHeading);
  const collapsed = signal(false);
  const roots = headings.filter(heading => heading.level === firstLevel);
  const activeRoot = computed(() => roots.findLast(heading => heading.index <= (currentHeading() ?? -1)));
  const visibleHeadings = computed(() => {
    if (!artifact) return headings;
    const root = activeRoot();
    const next = roots.find(heading => heading.index > (root?.index ?? -1));
    return headings.filter(heading => heading.level === firstLevel ||
      (heading.index >= (root?.index ?? -1) && heading.index < (next?.index ?? Infinity)));
  });
  const targets = new Map<number, ViewRef>();
  const headingPositions = new Map<number, number>();
  let jumpedTo: number | undefined;

  const trackScroll = ({ offset, contentSize, size }: ScrollEvent) => {
    props.preview.onScroll?.(offset.y);
    const scrollEnd = Math.max(0, contentSize.height - size.height);
    if (jumpedTo !== undefined) {
      const start = headingPositions.get(jumpedTo);
      if (start !== undefined && Math.abs(offset.y - Math.min(start, scrollEnd)) < 2) return;
      jumpedTo = undefined;
    }
    const current = scrollEnd > 0 && offset.y >= scrollEnd - 1
      ? headings.at(-1)
      : headings.findLast(({ index }) => (headingPositions.get(index) ?? Infinity) <= offset.y + 32);
    currentHeading.set(current?.index ?? firstHeading);
  };

  const jumpTo = (index: number) => {
    jumpedTo = index;
    currentHeading.set(index);
    outlineOpen.set(false);
    targets.get(index)?.reveal({ animated: false });
  };

  return (
    <View class={wide() ? "min-h-0 flex-1 flex-row" : "min-h-0 flex-1"}
      onLayout={({ bounds }) => wide.set(bounds.size.width >= outlineWidth + minimumReadingWidth)}>
      <Scroll ref={props.preview.scrollRef} accessibilityLabel="Markdown preview" class="min-h-0 min-w-0 flex-1" contentClass="items-center px-5"
        onScroll={trackScroll}>
        <View selectable class={artifact ? "w-full max-w-[780px] gap-6 pb-10 pt-8" : "w-full max-w-[740px] gap-5 pb-8 pt-6"}>
          {sections.map(({ document, heading }, index) => (
            <View
              ref={(node) => targets.set(index, node)}
              onLayout={heading ? ({ bounds }) => headingPositions.set(index, bounds.origin.y) : undefined}
            >
              <TextView document={document} selectable links="report"
                extensions={artifact ? mermaidExtension : []}
                renderCustom={artifact ? node => <MermaidDiagram source={node.text ?? ""} streaming={false} onPreview={openPreview} /> : undefined}
                renderImage={artifact ? image => {
                  const path = image.src.startsWith(prefix) ? image.src.slice(prefix.length) : image.src.replace(/^\.\//, "");
                  return images.has(path)
                    ? <AttachmentImage image={{ ...image, src: prefix + path }} workspaceId={props.preview.workspaceId!} onPreview={openPreview} />
                    : <Text>{image.alt || "Image unavailable"}</Text>;
                } : undefined}
                onSelectionChange={props.preview.onSelection ? ({ text, start }) =>
                  props.preview.onSelection?.(text, start == null || offsets[index] < 0 ? null : offsets[index] + start, props.rendered)
                  : undefined} />
            </View>
          ))}
        </View>
      </Scroll>
      {preview() && <ImagePreview src={preview()!.src} alt={preview()!.alt} onClose={() => preview.set(undefined)} />}
      {headings.length > 0 && (
        <View class={wide()
          ? "min-h-0 shrink-0 bg-dev-canvas px-1 pt-2"
          : "shrink-0 border-t border-dev-outline bg-dev-panel"}
          style={wide() ? { width: collapsed() ? 40 : outlineWidth } : undefined}>
          {wide() && artifact ? (
            <Button embedded accessibilityLabel={collapsed() ? "Show outline" : "Hide outline"}
              tooltip={<Tooltip><Text class="text-xs text-foreground">{collapsed() ? "Show outline" : "Hide outline"}</Text></Tooltip>}
              onPress={() => collapsed.update(value => !value)}
              class="mb-2 h-8 flex-row items-center justify-center gap-2 rounded-md px-2 hover:bg-dev-hover active:bg-dev-selected focus-visible:outline-2 focus-visible:outline-ring">
              <Icon name="listView" size={12} />
              {!collapsed() && <Text class="flex-1 text-(length:--text-meta) font-semibold uppercase tracking-[0.8px] text-dev-caption">On this page</Text>}
              {!collapsed() && <Icon name="chevronRight" size={11} />}
            </Button>
          ) : wide() ? (
            <View class="mx-2 mb-2 flex-row items-center gap-1 border-b border-dev-divider pb-2 pt-3">
              <Text class="flex-1 text-(length:--text-meta) font-semibold uppercase tracking-[0.8px] text-dev-caption">On this page</Text>
            </View>
          ) : (
            <Button embedded accessibilityLabel="On this page" selected={outlineOpen()} onPress={() => outlineOpen.update((open) => !open)}
              class="h-8 items-center justify-center px-3 hover:bg-dev-hover">
              <Text class="text-xs font-semibold text-dev-body">On this page</Text>
            </Button>
          )}
          {(wide() ? !collapsed() : outlineOpen()) && (
            <Scroll accessibilityLabel="Markdown outline" class={wide() ? "min-h-0 flex-1" : "max-h-[160px]"}
              contentClass={artifact ? "px-2 pb-2" : "gap-0.5 px-2 pb-2"}>
              {visibleHeadings().map(({ title, level, index }) => (
                <Button embedded
                  accessibilityLabel={`Jump to ${title}`}
                  selected={index === currentHeading()}
                  onPress={() => jumpTo(index)}
                  class="min-w-0 shrink-0 justify-center border-l border-dev-divider px-2 py-1 hover:bg-dev-hover selected:border-dev-link"
                  style={{ paddingLeft: artifact ? 12 + (level - firstLevel) * 12 : 8 + (level - firstLevel) * 10 }}
                >
                  <Text class={`line-clamp-2 text-xs leading-4 ${index === currentHeading() ? "text-dev-foreground" : "text-dev-caption"}`}>{title}</Text>
                </Button>
              ))}
            </Scroll>
          )}
        </View>
      )}
    </View>
  );
}
