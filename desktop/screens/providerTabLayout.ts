const gap = 2;
export const iconWidth = 28;
export const moreWidth = 44;

export function providerTabLayout(ids: string[], width: number, labelWidth: number,
  pinned: string[], filter: string, active: string) {
  const ordered = [...ids.filter((id) => pinned.includes(id)), ...ids.filter((id) => !pinned.includes(id))];
  const compact = !labelWidth || labelWidth > width;
  if (!compact || ids.length * (iconWidth + gap) - gap <= width) {
    return { compact, visible: ordered, hidden: [] };
  }
  const capacity = Math.max(1, Math.floor((width - moreWidth) / (iconWidth + gap)));
  // Reserve places for the filter and current model without moving them to the front.
  const priority = [filter, active].filter((id) => ids.includes(id));
  const chosen = new Set([...new Set([...priority, ...ordered])].slice(0, capacity));
  return { compact, visible: ordered.filter((id) => chosen.has(id)), hidden: ordered.filter((id) => !chosen.has(id)) };
}
