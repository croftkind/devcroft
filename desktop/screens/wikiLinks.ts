const slugPattern = /^[A-Za-z0-9][A-Za-z0-9_-]{0,79}(?:\/[A-Za-z0-9][A-Za-z0-9_-]{0,79})*$/;

export function validWikiSlug(slug: string) {
  return slug.length <= 384 && slugPattern.test(slug);
}

export function wikiLinkTarget(url: string) {
  const prefix = "devcroft:wiki/";
  const slug = url.startsWith(prefix) ? url.slice(prefix.length) : "";
  return validWikiSlug(slug) ? slug : undefined;
}

export function renderWikiLinks(markdown: string) {
  let fence = "";
  let inline = "";
  return markdown.split("\n").map((line) => {
    const marker = /^ {0,3}(?:> ?)*(`{3,}|~{3,})/.exec(line)?.[1];
    if (marker && (!fence || (marker[0] === fence[0] && marker.length >= fence.length))) {
      fence = fence ? "" : marker;
      inline = "";
      return line;
    }
    if (fence || /^(?: {4}|\t)/.test(line)) return line;
    if (!line.trim()) inline = "";
    return line.replace(/\\.|\x60+|\[\[([^\[\]\s]+)\]\]/g, (token, slug?: string) => {
      if (token.startsWith("`")) {
        if (!inline) inline = token;
        else if (inline === token) inline = "";
      }
      return !inline && slug && validWikiSlug(slug) ? `[${slug}](devcroft:wiki/${slug})` : token;
    });
  }).join("\n");
}
