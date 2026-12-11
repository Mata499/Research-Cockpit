export function readableZoteroItem(item: { itemType: string; parentKey: string | null }): boolean {
  // An attached PDF is a child of the parent bibliography entry, not a second paper.
  return item.itemType !== "note"
    && item.itemType !== "annotation"
    && (item.itemType !== "attachment" || !item.parentKey);
}
