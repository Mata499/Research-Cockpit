export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 1024) return `${Math.max(0, bytes || 0)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function fileBaseName(displayName: string, extension: string): string {
  if (!extension) return displayName;
  const suffix = `.${extension}`;
  return displayName.toLowerCase().endsWith(suffix.toLowerCase())
    ? displayName.slice(0, -suffix.length)
    : displayName;
}
