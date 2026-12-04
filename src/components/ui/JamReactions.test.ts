import { describe, expect, it } from "vitest";

import { extractCustomEmoji } from "./JamReactions";

describe("extractCustomEmoji", () => {
  it("ignores plain text and arbitrary non-emoji Unicode letters", () => {
    expect(extractCustomEmoji("")).toBeNull();
    expect(extractCustomEmoji("fire")).toBeNull();
    expect(extractCustomEmoji("é")).toBeNull();
    expect(extractCustomEmoji("日本語")).toBeNull();
  });

  it("extracts the emoji instead of a leading letter", () => {
    expect(extractCustomEmoji("a 👌")).toBe("👌");
    expect(extractCustomEmoji("ok 🔥")).toBe("🔥");
  });

  it("preserves ZWJ, skin-tone, flag, and keycap emoji graphemes", () => {
    expect(extractCustomEmoji("👍🏽")).toBe("👍🏽");
    expect(extractCustomEmoji("🇺🇸")).toBe("🇺🇸");
    expect(extractCustomEmoji("1️⃣")).toBe("1️⃣");
    expect(extractCustomEmoji("❤️‍🔥")).toBe("❤️‍🔥");
  });
});
