// SPDX-License-Identifier: Apache-2.0

/** What has to be typed to turn one text into another, if the caret is at its end: delete characters, then add some. */
export interface Edit {
  remove: number;
  insert: string[];
}

/** The keyboard of the TV replaces whole words when the user picks a suggestion, so it is not enough to look at the end. */
export function editBetween(before: string, after: string): Edit {
  const [old, now] = [Array.from(before), Array.from(after)];
  let same = 0;
  while (same < old.length && same < now.length && old[same] === now[same]) same++;
  return { remove: old.length - same, insert: now.slice(same) };
}
