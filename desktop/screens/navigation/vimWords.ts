export function charClass(ch: string): 0 | 1 | 2 {
  if (!ch || /\s/.test(ch)) return 0;
  if (/[A-Za-z0-9_]/.test(ch)) return 1;
  return 2;
}

// Both editors use UTF-16 offsets. Their line and document boundaries differ.
export function previousWordStart(text: string, offset: number) {
  let i = Math.max(0, offset - 1);
  while (i > 0 && charClass(text[i]) === 0) i--;
  const cls = charClass(text[i]);
  while (i > 0 && charClass(text[i - 1]) === cls) i--;
  return i;
}

export function skipWord(text: string, offset: number) {
  const cls = charClass(text[offset]);
  if (cls !== 0) while (offset < text.length && charClass(text[offset]) === cls) offset++;
  return offset;
}
