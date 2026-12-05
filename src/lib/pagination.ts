/** Whether a full page means another page may be available. */
export function pageHasMore<T>(items: T[], pageSize: number): boolean {
  return items.length >= pageSize;
}

/** Offset for the next page after the items already loaded. */
export function nextPageOffset(loadedCount: number): number {
  return Math.max(0, loadedCount);
}
