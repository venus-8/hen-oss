import { expect, test } from "bun:test";
import { verifyTeam, versionInfo } from "./build-app";

test("an exported tree has a non-release version without git", () => {
  expect(versionInfo({}, "", "", "", false)).toEqual({ version: "0.0.0", build: "0", revision: "dev" });
});
test("tags and explicit versions preserve workspace version semantics", () => {
  expect(versionInfo({}, "v1.2.3", "42", "abc123", true)).toEqual({ version: "1.2.3", build: "42", revision: "abc123-dirty" });
  expect(versionInfo({ HEN_VERSION: "2.0.0", HEN_BUILD: "0", HEN_REVISION: "custom" }, "v1", "3", "abc", false)).toEqual({ version: "2.0.0", build: "0", revision: "custom" });
});
test("team verification accepts only the entire matching field", () => {
  expect(() => verifyTeam("TeamIdentifier=FIXTURE\n", "FIXTURE")).not.toThrow();
  expect(() => verifyTeam("TeamIdentifier=FIXTUREother\n", "FIXTURE")).toThrow();
  expect(() => verifyTeam("TeamIdentifier=not set\n", "FIXTURE")).toThrow();
  expect(() => verifyTeam("TeamIdentifier=not set\n", undefined)).not.toThrow();
});
