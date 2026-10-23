/** QQ CalDAV stores EVminders-style tasks as VEVENT with a leading status emoji. */
export type QqEventKind = "event" | "todo" | "done";

const markers: ReadonlyArray<readonly [string, QqEventKind]> = [
  ["✔️", "done"], ["☑️", "done"], ["✅", "done"],
  ["✔", "done"], ["☑", "done"], ["✓", "done"],
  ["⭕️", "todo"], ["⭕", "todo"], ["🔘", "todo"],
];

export function parseQqEventTitle(rawTitle: string): { kind: QqEventKind; title: string } {
  const title = rawTitle.trim();
  for (const [marker, kind] of markers) {
    if (!title.startsWith(marker)) continue;
    const content = title.slice(marker.length).replace(/^[\s：:]*/, "").trim();
    return { kind, title: content };
  }
  return { kind: "event", title };
}

/** Prevent duplicated emoji when a user pastes an already-marked title. */
export function formatQqEventTitle(kind: QqEventKind, rawTitle: string): string {
  const title = parseQqEventTitle(rawTitle).title.trim();
  if (!title) return "";
  if (kind === "todo") return `⭕ ${title}`;
  if (kind === "done") return `✔️ ${title}`;
  return title;
}
