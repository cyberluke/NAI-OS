// @ts-nocheck — Deno test file (uses Deno.test and @std/assert)
import { assertEquals, assertMatch } from "@std/assert";
import { BUG_REPORT_EMAIL, BUG_REPORT_MAILTO, buildBugReportMailto } from "./reportBug.ts";

Deno.test("buildBugReportMailto targets bugs@nai-haus.com via mailto scheme", () => {
  const uri = buildBugReportMailto();
  assertEquals(BUG_REPORT_EMAIL, "bugs@nai-haus.com");
  assertEquals(uri, BUG_REPORT_MAILTO);
  assertEquals(uri, "mailto:bugs@nai-haus.com");
});

Deno.test("buildBugReportMailto contains no cmd/shell metacharacters", () => {
  const uri = buildBugReportMailto();
  assertMatch(uri, /^mailto:[a-z0-9._%+-]+@[a-z0-9.-]+\.[a-z]{2,}$/i);
  assertEquals(uri.includes("%"), false);
  assertEquals(uri.includes("&"), false);
  assertEquals(uri.includes('"'), false);
});
