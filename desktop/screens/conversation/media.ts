import { ContentHost, type MediaImageDto } from "devcroft/native";

export type MediaSource = { workspaceId: string; conversationId: string } & (
  { kind: "media"; mediaId: string } |
  { kind: "legacy"; timelineItemSeq?: number; workRequestId?: string; anchorIndex: number }
);

const thumbnails = new Map<string, MediaImageDto>();
const pending = new Map<string, Promise<MediaImageDto>>();
const limit = 24 * 1024 * 1024;
let bytes = 0;

export function peekCachedImage(source: MediaSource, maxEdgePx: number): MediaImageDto | undefined {
  if (!maxEdgePx || !source.conversationId) return undefined;
  return thumbnails.get(JSON.stringify([source, maxEdgePx]));
}

export function fetchImage(source: MediaSource, maxEdgePx: number): Promise<MediaImageDto> {
  const { workspaceId, conversationId } = source;
  if (!conversationId) return Promise.reject(new Error("Missing conversation"));
  const load = () => source.kind === "media"
    ? ContentHost.getConversationMedia({ workspaceId, requestingConversationId: conversationId, mediaId: source.mediaId, maxEdgePx })
    : ContentHost.getLegacyAttachmentImage({ workspaceId, conversationId, timelineItemSeq: source.timelineItemSeq,
        workRequestId: source.workRequestId, anchorIndex: source.anchorIndex, maxEdgePx });
  if (!maxEdgePx) return load();
  const key = JSON.stringify([source, maxEdgePx]);
  const cached = thumbnails.get(key);
  if (cached) {
    thumbnails.delete(key);
    thumbnails.set(key, cached);
    return Promise.resolve(cached);
  }
  const active = pending.get(key);
  if (active) return active;
  const request = load().then(image => {
    const cost = image.src.length * 2;
    if (cost <= limit) {
      while (bytes + cost > limit) {
        const oldest = thumbnails.keys().next().value;
        if (oldest === undefined) break;
        bytes -= thumbnails.get(oldest)!.src.length * 2;
        thumbnails.delete(oldest);
      }
      bytes += cost;
      thumbnails.set(key, image);
    }
    return image;
  }).finally(() => pending.delete(key));
  pending.set(key, request);
  return request;
}
