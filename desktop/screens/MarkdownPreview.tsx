import { Scroll, View, signal, type ScrollEvent, type ViewRef } from "nsh";
import { Button, TextView, type TextViewDocument } from "nsh/base";
import { Text } from "./fontScale";
import { invalidateHintsOnScroll } from "./navigation/hintRegistry";

type Heading = { title: string; level: number };
type Section = { document: TextViewDocument; heading?: Heading };

const outlineWidth = 264;
const minimumReadingWidth = 404;

function markdownSections(markdown: string): Section[] {
  const parsed = TextView.parse(markdown, { html: false, images: false });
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

export function MarkdownPreview(props: { markdown: string }) {
  return <>{() => {
    const sections = markdownSections(props.markdown);
    return <MarkdownDocument sections={sections} />;
  }}</>;
}

function MarkdownDocument(props: { sections: Section[] }) {
  const sections = props.sections;
  const headings = sections.flatMap(({ heading }, index) => heading ? [{ ...heading, index }] : []);
  const firstHeading = headings[0]?.index;
  const firstLevel = headings.reduce((level, heading) => Math.min(level, heading.level), 6);
  const wide = signal(true);
  const outlineOpen = signal(false);
  const currentHeading = signal(firstHeading);
  const targets = new Map<number, ViewRef>();
  const headingPositions = new Map<number, number>();
  let jumpedTo: number | undefined;

  const trackScroll = ({ offset, contentSize, size }: ScrollEvent) => {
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
      <Scroll accessibilityLabel="Markdown preview" class="min-h-0 min-w-0 flex-1" contentClass="items-center px-5"
        onScroll={(event) => {
          invalidateHintsOnScroll();
          trackScroll(event);
        }}>
        <View selectable class="w-full max-w-[740px] gap-5 pb-8 pt-6">
          {sections.map(({ document, heading }, index) => (
            <View
              ref={(node) => targets.set(index, node)}
              onLayout={heading ? ({ bounds }) => headingPositions.set(index, bounds.origin.y) : undefined}
            >
              <TextView document={document} selectable links="report" />
            </View>
          ))}
        </View>
      </Scroll>
      {headings.length > 0 && (
        <View class={wide()
          ? "min-h-0 shrink-0 border-l border-[#24242a] bg-[#111115]"
          : "shrink-0 border-t border-[#24242a] bg-[#111115]"}
          style={wide() ? { width: outlineWidth } : undefined}>
          {wide() ? (
            <Text class="px-3 pb-2 pt-3 text-[11px] font-semibold text-[#dedee6]">On this page</Text>
          ) : (
            <Button accessibilityLabel="On this page" selected={outlineOpen()} onPress={() => outlineOpen.update((open) => !open)}
              class="h-8 items-center justify-center px-3 hover:bg-[#1c1c24]">
              <Text class="text-[11px] font-semibold text-[#dedee6]">On this page</Text>
            </Button>
          )}
          {(wide() || outlineOpen()) && (
            <Scroll accessibilityLabel="Markdown outline" class={wide() ? "min-h-0 flex-1" : "max-h-[160px]"}
              contentClass="gap-0.5 px-2 pb-2">
              {headings.map(({ title, level, index }) => (
                <Button
                  accessibilityLabel={`Jump to ${title}`}
                  selected={index === currentHeading()}
                  onPress={() => jumpTo(index)}
                  class="min-w-0 shrink-0 justify-center rounded px-2 py-1.5 hover:bg-[#1c1c24] selected:bg-[#22283a]"
                  style={{ paddingLeft: 8 + (level - firstLevel) * 10 }}
                >
                  <Text class="line-clamp-1 text-[11.5px] text-[#c3c3cf]">{title}</Text>
                </Button>
              ))}
            </Scroll>
          )}
        </View>
      )}
    </View>
  );
}
