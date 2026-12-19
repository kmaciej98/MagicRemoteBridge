// SPDX-License-Identifier: Apache-2.0

/** What a build without a version calls itself. It can replace any version, and any version can replace it. */
export const DEVELOPMENT_VERSION = "0.0.0";

export const isDevelopment = (version: string) => version === DEVELOPMENT_VERSION;

/** Negative if `a` is older than `b`, positive if it is newer. Versions are numbers with dots. */
export function compareVersions(a: string, b: string): number {
  const [left, right] = [a, b].map((version) => version.split(".").map((part) => Number.parseInt(part, 10) || 0));
  for (let i = 0; i < Math.max(left!.length, right!.length); i++) {
    const difference = (left![i] ?? 0) - (right![i] ?? 0);
    if (difference !== 0) return difference;
  }
  return 0;
}
