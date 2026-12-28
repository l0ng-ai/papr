import { describe, expect, it, vi } from "vitest";

const strings: Record<string, string> = {
  "error.noAiKey": "No key",
  "error.network": "Network error: ",
  "error.unknown": "Unknown",
};
vi.mock("../i18n", () => ({
  default: {
    exists: (key: string) => key in strings,
    t: (key: string, args?: { detail?: string }) => strings[key] + (args?.detail ?? ""),
  },
}));

import { errorText } from "./errors";

/** What a rejected `invoke()` looks like. */
const rejection = (message: string, code = "error") =>
  Object.assign(new Error(message), { code });

describe("errorText", () => {
  it("translates backend errors that arrive with the generic code", () => {
    expect(errorText(rejection("noAiKey"))).toBe("No key");
    expect(errorText(rejection("network error: timed out"))).toBe("Network error: timed out");
    expect(errorText(rejection("disk is full"))).toBe("disk is full");
  });

  it("shows the message of a plugin error without a translation", () => {
    expect(errorText(rejection("the app is not installed", "not_installed"))).toBe(
      "the app is not installed",
    );
  });

  it("translates structured errors by code", () => {
    expect(errorText({ code: "noAiKey" })).toBe("No key");
    expect(errorText({ code: "nope" })).toBe("Unknown");
  });
});
