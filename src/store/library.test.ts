import { beforeEach, describe, expect, it, vi } from "vitest";

const setRatingMock = vi.hoisted(() => vi.fn());
const setStarMock = vi.hoisted(() => vi.fn());
vi.mock("../lib/ipc", () => ({
  api: { setRating: setRatingMock, setStar: setStarMock },
}));

import { useLibrary } from "./library";

describe("library ratings", () => {
  beforeEach(() => {
    setRatingMock.mockReset();
    setStarMock.mockReset();
    useLibrary.setState({ stars: {}, ratings: {} });
  });

  it("falls back to the server rating and clamps invalid values", () => {
    expect(useLibrary.getState().getRating("song", "a", 3)).toBe(3);
    expect(useLibrary.getState().getRating("song", "a", undefined)).toBe(0);
    expect(useLibrary.getState().getRating("song", "a", 9)).toBe(5);
    expect(useLibrary.getState().getRating("song", "a", -2)).toBe(0);
  });

  it("updates optimistically and sends the absolute rating", async () => {
    setRatingMock.mockResolvedValue(undefined);

    useLibrary.getState().setRating("song", "a", 4, 0);

    expect(useLibrary.getState().getRating("song", "a", 0)).toBe(4);
    expect(setRatingMock).toHaveBeenCalledWith("a", 4);
    await Promise.resolve();
    expect(useLibrary.getState().getRating("song", "a", 0)).toBe(4);
  });

  it("clears a rating when set to zero", async () => {
    setRatingMock.mockResolvedValue(undefined);

    useLibrary.getState().setRating("song", "a", 0, 4);

    expect(useLibrary.getState().getRating("song", "a", 4)).toBe(0);
    expect(setRatingMock).toHaveBeenCalledWith("a", 0);
  });

  it("rolls back when the server rejects the rating", async () => {
    setRatingMock.mockRejectedValue(new Error("forbidden"));

    useLibrary.getState().setRating("song", "a", 5, 2);

    expect(useLibrary.getState().getRating("song", "a", 2)).toBe(5);
    await vi.waitFor(() => {
      expect(useLibrary.getState().getRating("song", "a", 2)).toBe(2);
    });
  });
});
