export const BUG_REPORT_EMAIL = "bugs@nai-haus.com";
export const BUG_REPORT_MAILTO = `mailto:${BUG_REPORT_EMAIL}`;

/**
 * Returns the canonical mailto URI for the 1-click Report bug action.
 * Kept strictly free of shell-unsafe metacharacters (%, &, quotes) so native
 * Windows ShellExecute / cmd start always launches the default mail client
 * with the recipient pre-filled cleanly.
 */
export function buildBugReportMailto(): string {
  return BUG_REPORT_MAILTO;
}
