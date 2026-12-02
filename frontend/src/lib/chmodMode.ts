/** issue #97: octal POSIX mode grammar shared by the chmod dialog and tests.
 *
 * Matches the backend `parse_octal_mode`: an optional leading zero followed
 * by 3–4 octal digits, capped at 0o7777 (setuid/setgid/sticky included).
 */
export function parseChmodMode(text: string): number | null {
  const trimmed = text.trim();
  if (!/^0?[0-7]{3,4}$/.test(trimmed)) return null;
  const value = Number.parseInt(trimmed, 8);
  return value <= 0o7777 ? value : null;
}

export function isValidChmodMode(text: string): boolean {
  return parseChmodMode(text) !== null;
}

/** Defaults offer the common umask result for the entry kind. */
export function defaultChmodMode(kind: "file" | "directory"): string {
  return kind === "directory" ? "0755" : "0644";
}
