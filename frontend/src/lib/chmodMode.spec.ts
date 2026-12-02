import { describe, expect, it } from "vitest";
import { defaultChmodMode, isValidChmodMode, parseChmodMode } from "./chmodMode";

describe("chmod mode grammar (issue #97)", () => {
  it("accepts 3–4 digit octal with an optional leading zero", () => {
    expect(parseChmodMode("644")).toBe(0o644);
    expect(parseChmodMode("0644")).toBe(0o644);
    expect(parseChmodMode("755")).toBe(0o755);
    expect(parseChmodMode("7777")).toBe(0o7777);
    expect(parseChmodMode("0000")).toBe(0);
    expect(parseChmodMode(" 640 ")).toBe(0o640);
    // A leading zero plus four digits is the same 0o7777-bounded value.
    expect(parseChmodMode("06444")).toBe(0o6444);
  });

  it("rejects non-octal, out-of-range and malformed values", () => {
    for (const value of ["", "8", "abc", "10000", "12345", "-644", "64"]) {
      expect(isValidChmodMode(value), value).toBe(false);
    }
  });

  it("defaults mirror the common umask result per entry kind", () => {
    expect(defaultChmodMode("directory")).toBe("0755");
    expect(defaultChmodMode("file")).toBe("0644");
  });
});
