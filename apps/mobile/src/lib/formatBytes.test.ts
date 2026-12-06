import { describe, expect, it } from "vite-plus/test";

import { formatBytes } from "./formatBytes";

describe("formatBytes", () => {
  it("promotes values just under the next unit instead of formatting 1024 KB or 1024 MB", () => {
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(1024 * 1024 - 1)).toBe("1.0 MB");
    expect(formatBytes(1024 ** 3 - 1)).toBe("1.0 GB");
    expect(formatBytes(5 * 1024)).toBe("5.0 KB");
    expect(formatBytes(500 * 1024)).toBe("500 KB");
  });
});
