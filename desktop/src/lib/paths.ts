/** Cross-platform path helpers handling both POSIX `/` and Windows `\` separators. */

/** Returns the last non-empty segment of a filesystem path. */
export function fileName(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, '');
  const parts = trimmed.split(/[\\/]/);
  return parts.pop() || path;
}

/** Returns the trailing `count` parent folder segments for compact display. */
export function parentTail(path: string, count = 2): string {
  const parts = path.split(/[\\/]/);
  return parts.slice(Math.max(0, parts.length - (count + 1)), -1).join('/');
}

/** Whether `path` lies inside `folder` (separator-agnostic). */
export function isInsideFolder(path: string, folder: string): boolean {
  const norm = (s: string) => s.replace(/\\/g, '/').replace(/\/+$/, '');
  const a = norm(path);
  const b = norm(folder);
  return a === b || a.startsWith(`${b}/`);
}
