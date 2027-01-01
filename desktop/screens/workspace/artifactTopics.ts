import { computed, signal } from "nsh";
import type { ArtifactSummaryDto } from "devcroft/native";
import { artifactFormat } from "../ArtifactView";

export const topicLabel = (topic: string) => topic || "Uncategorized";

type TopicRow = {
  key: string;
  topic: string;
  count: number;
  expanded: boolean;
  artifact?: undefined;
};
type ArtifactRow = { key: string; topic: string; artifact: ArtifactSummaryDto };

export function createArtifactTopics(
  workspace: () => string, artifacts: () => ArtifactSummaryDto[], selectedId: () => string | undefined,
  query: () => string, format: () => string,
) {
  const expansion = signal(new Map<string, boolean>());
  const key = (topic: string) => JSON.stringify([workspace(), topic]);
  const filtering = () => !!query().trim() || format() !== "all";
  const setExpanded = (topic: string, open: boolean) => {
    if (filtering()) return;
    expansion.update(previous => new Map(previous).set(key(topic), open));
  };
  const groups = computed(() => {
    const byTopic = new Map<string, ArtifactSummaryDto[]>();
    for (const artifact of artifacts()) {
      const topic = artifact.topic ?? "";
      const items = byTopic.get(topic) ?? [];
      items.push(artifact);
      byTopic.set(topic, items);
    }
    return [...byTopic].sort(([a], [b]) => !a ? 1 : !b ? -1 : a.localeCompare(b));
  });
  const rows = computed(() => {
    const result: (TopicRow | ArtifactRow)[] = [];
    const text = query().trim().toLowerCase();
    for (const [topic, items] of groups()) {
      const matched = !filtering() ? items : items.filter(a =>
        (format() === "all" || a.mimeType === format() || (format() === "image" && a.mimeType.startsWith("image/"))) &&
        `${topicLabel(topic)} ${a.title} ${artifactFormat(a.mimeType)}`.toLowerCase().includes(text));
      if (!matched.length) continue;
      const autoOpen = groups().length === 1 || matched.some(a => a.artifactId === selectedId());
      const expanded = filtering() || (expansion().get(key(topic)) ?? autoOpen);
      result.push({ key: `topic:${topic}`, topic, count: matched.length, expanded });
      if (expanded) for (const artifact of matched) result.push({ key: artifact.artifactId, topic, artifact });
    }
    return result;
  });
  const navigable = computed(() => filtering() ? rows().filter(row => row.artifact) : rows());
  return { groups, rows, navigable, filtering, setExpanded };
}
