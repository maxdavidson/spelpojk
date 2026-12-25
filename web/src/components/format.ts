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

/**
 * When a save was made, in the user's locale: "14:32" for today, and with the
 * date for any other day, such as "Dec 24, 14:32".
 */
export function formatSavedAt(time: number): string {
  const date = new Date(time);
  const now = new Date();
  const options: Intl.DateTimeFormatOptions = {
    hour: "2-digit",
    minute: "2-digit",
  };
  if (date.toDateString() !== now.toDateString()) {
    options.month = "short";
    options.day = "numeric";
  }
  if (date.getFullYear() !== now.getFullYear()) {
    options.year = "numeric";
  }
  return date.toLocaleString([], options);
}

/** A ROM's file name without its extension, for showing. */
export function gameName(fileName: string): string {
  return fileName.replace(/\.(gbc?|zip)$/i, "");
}
