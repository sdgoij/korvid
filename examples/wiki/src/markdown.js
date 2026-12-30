// HTML-to-Markdown conversion, Markdown block parsing and Wikipedia title
// helpers. Everything here is pure so it can run in the headless test runner.

const NAMED_ENTITIES = {
  amp: "&",
  lt: "<",
  gt: ">",
  quot: '"',
  apos: "'",
  nbsp: " ",
  ndash: "–",
  mdash: "—",
  hellip: "…",
  lsquo: "‘",
  rsquo: "’",
  ldquo: "“",
  rdquo: "”",
  middot: "·",
  copy: "©",
  reg: "®",
  trade: "™",
  times: "×",
  deg: "°",
  shy: "",
  zwj: "",
  zwnj: "",
  lrm: "",
  rlm: "",
};

export function decodeEntities(text) {
  return String(text).replace(/&(#x[0-9a-fA-F]+|#[0-9]+|[a-zA-Z][a-zA-Z0-9]+);/g, (match, body) => {
    if (body[0] === "#") {
      const hex = body[1] === "x" || body[1] === "X";
      const code = hex ? parseInt(body.slice(2), 16) : parseInt(body.slice(1), 10);
      if (Number.isFinite(code) && code > 0 && code <= 0x10ffff) {
        try {
          return String.fromCodePoint(code);
        } catch (error) {
          return match;
        }
      }
      return match;
    }
    const mapped = NAMED_ENTITIES[body.toLowerCase()];
    return mapped === undefined ? match : mapped;
  });
}

export function stripHtml(html) {
  return decodeEntities(String(html).replace(/<[^>]*>/g, " "))
    .replace(/\s+/g, " ")
    .trim();
}

export function normalizeTitle(title) {
  return String(title).replace(/\u00a0/g, " ").replace(/\s+/g, " ").trim();
}

export function titleKey(title) {
  return normalizeTitle(title).toLowerCase();
}

function attribute(attrs, name) {
  const pattern = new RegExp("\\b" + name + "\\s*=\\s*(\"([^\"]*)\"|'([^']*)'|([^\\s>]+))", "i");
  const match = pattern.exec(attrs);
  if (match === null) {
    return null;
  }
  return decodeEntities(match[2] !== undefined ? match[2] : match[3] !== undefined ? match[3] : match[4] || "");
}

function normalizeImageUrl(url) {
  let value = String(url).trim();
  if (value.startsWith("//")) {
    value = "https:" + value;
  } else if (value.startsWith("/")) {
    value = "https://en.wikipedia.org" + value;
  }
  return value;
}

const IMAGE_EXTENSION = /\.(png|jpe?g|gif|webp|svg|bmp|tiff?)$/i;

export function extractImages(html) {
  const images = [];
  const seen = {};
  const tagPattern = /<img\b([^>]*)>/gi;
  let match;
  while ((match = tagPattern.exec(String(html))) !== null) {
    const attrs = match[1];
    const rawSrc = attribute(attrs, "src");
    if (rawSrc === null || rawSrc.length === 0 || rawSrc.startsWith("data:")) {
      continue;
    }
    const url = normalizeImageUrl(rawSrc);
    if (!url.startsWith("https://upload.wikimedia.org/")) {
      continue;
    }
    const path = url.split(/[?#]/)[0];
    if (!IMAGE_EXTENSION.test(path)) {
      continue;
    }
    if (seen[url] === true) {
      continue;
    }
    seen[url] = true;
    const alt = attribute(attrs, "alt");
    images.push({ url: url, alt: alt === null ? "" : alt });
  }
  return images;
}

function inlineHtml(html) {
  let text = String(html);
  text = text.replace(/<code\b[^>]*>([\s\S]*?)<\/code>/gi, (match, body) => {
    return "`" + decodeEntities(body.replace(/<[^>]*>/g, "")) + "`";
  });
  text = text.replace(/<\/?(b|strong)\b[^>]*>/gi, "**");
  text = text.replace(/<\/?(i|em)\b[^>]*>/gi, "*");
  text = text.replace(/<\/?(s|del)\b[^>]*>/gi, "~~");
  text = text.replace(/<[^>]*>/g, "");
  return decodeEntities(text).replace(/\s+/g, " ").trim();
}

function linkUrl(href) {
  const value = String(href).trim();
  if (value.startsWith("./")) {
    return "https://en.wikipedia.org/wiki/" + value.slice(2);
  }
  if (value.startsWith("/wiki/")) {
    return "https://en.wikipedia.org" + value;
  }
  if (value.startsWith("//")) {
    return "https:" + value;
  }
  if (value.startsWith("#")) {
    return value;
  }
  if (value.startsWith("/")) {
    return "https://en.wikipedia.org" + value;
  }
  return value;
}

function cleanMarkdownLines(text) {
  return text
    .split("\n")
    .map((line) => line.replace(/[ \t]+/g, " ").trim())
    .join("\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

export function htmlToMarkdown(html) {
  const source = String(html);
  const images = extractImages(source);
  const preBlocks = [];
  let text = source;

  text = text.replace(/<!--[\s\S]*?-->/g, "");
  text = text.replace(/<(script|style|noscript|template)\b[^>]*>[\s\S]*?<\/\1>/gi, "");
  text = text.replace(/<sup\b[^>]*class="[^"]*reference[^"]*"[^>]*>[\s\S]*?<\/sup>/gi, "");
  text = text.replace(/<table\b[\s\S]*?<\/table>/gi, "\n\n");
  text = text.replace(/<pre\b[^>]*>([\s\S]*?)<\/pre>/gi, (match, body) => {
    const code = decodeEntities(body.replace(/<[^>]*>/g, "")).replace(/\s+$/, "");
    const marker = "\u0000PRE" + preBlocks.length + "\u0000";
    preBlocks.push("```\n" + code + "\n```");
    return "\n\n" + marker + "\n\n";
  });
  text = text.replace(/<img\b[^>]*>/gi, "");

  text = text.replace(/<a\b([^>]*)>([\s\S]*?)<\/a>/gi, (match, attrs, body) => {
    const href = attribute(attrs, "href");
    const label = inlineHtml(body);
    if (href === null || href.length === 0) {
      return label;
    }
    return "[" + label + "](" + linkUrl(href) + ")";
  });
  text = text.replace(/<h([1-6])\b[^>]*>([\s\S]*?)<\/h\1>/gi, (match, level, body) => {
    return "\n\n" + "#".repeat(Number(level)) + " " + inlineHtml(body) + "\n\n";
  });
  text = text.replace(/<code\b[^>]*>([\s\S]*?)<\/code>/gi, (match, body) => {
    return "`" + decodeEntities(body.replace(/<[^>]*>/g, "")) + "`";
  });
  text = text.replace(/<\/?(b|strong)\b[^>]*>/gi, "**");
  text = text.replace(/<\/?(i|em)\b[^>]*>/gi, "*");
  text = text.replace(/<\/?(s|del)\b[^>]*>/gi, "~~");
  text = text.replace(/<li\b[^>]*>/gi, "\n- ");
  text = text.replace(/<\/li>/gi, "\n");
  text = text.replace(/<\/?(ul|ol)\b[^>]*>/gi, "\n");
  text = text.replace(/<\/?blockquote\b[^>]*>/gi, "\n\n");
  text = text.replace(/<br\s*\/?>/gi, "\n");
  text = text.replace(/<\/?(p|div|section|article|header|footer|aside|figure|figcaption|dd|dt|caption|tr)\b[^>]*>/gi, "\n\n");
  text = text.replace(/<\/?(td|th)\b[^>]*>/gi, " ");
  text = text.replace(/<[^>]*>/g, "");
  text = decodeEntities(text).replace(/\u00a0/g, " ");

  let cleaned = cleanMarkdownLines(text);
  for (let index = 0; index < preBlocks.length; index++) {
    cleaned = cleaned.replace("\u0000PRE" + index + "\u0000", preBlocks[index]);
  }
  return { markdown: cleaned.trim(), images: images };
}

export function stripInlineMarkdown(text) {
  return String(text)
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .replace(/\*\*([^*]+)\*\*/g, "$1")
    .replace(/__([^_]+)__/g, "$1")
    .replace(/\*([^*]+)\*/g, "$1")
    .replace(/_([^_]+)_/g, "$1")
    .replace(/~~([^~]+)~~/g, "$1")
    .replace(/`([^`]+)`/g, "$1");
}

export function summaryFromMarkdown(markdown, maxLength = 240) {
  const plain = String(markdown)
    .replace(/```[\s\S]*?```/g, " ")
    .replace(/^#{1,6}\s+/gm, "")
    .replace(/^\s*[-*]\s+/gm, "")
    .replace(/^>\s?/gm, "")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .replace(/[*_`~]/g, "")
    .replace(/\s+/g, " ")
    .trim();
  if (plain.length <= maxLength) {
    return plain;
  }
  return plain.slice(0, maxLength).replace(/\s+\S*$/, "") + "…";
}

export function markdownBlocks(markdown) {
  const lines = String(markdown).split("\n");
  const blocks = [];
  let paragraph = [];
  let code = null;
  const flushParagraph = () => {
    if (paragraph.length > 0) {
      blocks.push({ kind: "paragraph", text: paragraph.join(" ") });
      paragraph = [];
    }
  };
  for (const rawLine of lines) {
    const line = rawLine.replace(/\s+$/, "");
    if (code !== null) {
      if (line.trim().startsWith("```")) {
        blocks.push({ kind: "code", text: code.join("\n") });
        code = null;
      } else {
        code.push(rawLine);
      }
      continue;
    }
    if (line.trim().startsWith("```")) {
      flushParagraph();
      code = [];
      continue;
    }
    if (line.trim() === "") {
      flushParagraph();
      continue;
    }
    const heading = /^(#{1,6})\s+(.*)$/.exec(line);
    if (heading !== null) {
      flushParagraph();
      blocks.push({ kind: "heading", level: heading[1].length, text: stripInlineMarkdown(heading[2]) });
      continue;
    }
    const list = /^\s*[-*]\s+(.*)$/.exec(line);
    if (list !== null) {
      flushParagraph();
      blocks.push({ kind: "list", text: stripInlineMarkdown(list[1]) });
      continue;
    }
    const quote = /^\s*>\s?(.*)$/.exec(line);
    if (quote !== null) {
      flushParagraph();
      blocks.push({ kind: "quote", text: stripInlineMarkdown(quote[1]) });
      continue;
    }
    paragraph.push(stripInlineMarkdown(line));
  }
  flushParagraph();
  if (code !== null) {
    blocks.push({ kind: "code", text: code.join("\n") });
  }
  return blocks;
}
