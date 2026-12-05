import { describe, expect, it } from "vitest";

import { nextPageOffset, pageHasMore } from "./pagination";

describe("paged library helpers", () => {
  it("continues only when the server returned a full page", () => {
    expect(pageHasMore([1, 2, 3], 3)).toBe(true);
    expect(pageHasMore([1, 2], 3)).toBe(false);
    expect(pageHasMore([], 3)).toBe(false);
  });

  it("uses the loaded item count as the next server offset", () => {
    expect(nextPageOffset(0)).toBe(0);
    expect(nextPageOffset(240)).toBe(240);
    expect(nextPageOffset(-10)).toBe(0);
  });
});
