/** A byte count for people: "512 B", "96 KB", "1.5 MB". */
export function formatSize(bytes: number): string {
  if (bytes < 1024) {
    return `${bytes} B`;
  }
  if (bytes < 1024 * 1024) {
    return `${(bytes / 1024).toFixed(0)} KB`;
  }
  // Whole megabytes drop the ".0", so 8 MB reads "8 MB" and 1.5 MB still reads "1.5 MB".
  return `${Number((bytes / (1024 * 1024)).toFixed(1))} MB`;
}

/** A clock time in the user's locale, such as "14:32". */
export function formatClock(time: number): string {
  return new Date(time).toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
  });
}
