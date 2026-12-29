export interface DisambigWorkspaceLike {
  id: string;
  baseName: string;
  parentHint: string | null;
  cwd?: string | null;
  displayName?: string | null;
  key?: string | null;
  sourceLabels?: string[];
}

const DRIVE_RE = /^[a-zA-Z]:$/;

/**
 * Strip OS drive prefix (`C:`) and home/AppData boilerplate (`Users/<name>/AppData/Roaming`
 * or `Users/<name>`) while preserving real directory hierarchy segments.
 */
function meaningfulPathSegments(raw: string): string[] {
  const segs = raw
    .replace(/\\/g, "/")
    .split("/")
    .map((s) => s.trim())
    .filter((s) => s.length > 0 && !DRIVE_RE.test(s));

  let start = 0;
  // Strip `Users/<username>` or `home/<username>`
  if (
    segs.length >= 2 &&
    (segs[0].toLowerCase() === "users" || segs[0].toLowerCase() === "home")
  ) {
    start = 2;
    // Strip Windows `AppData/Roaming` or `AppData/Local`
    if (
      segs.length >= start + 2 &&
      segs[start].toLowerCase() === "appdata" &&
      (segs[start + 1].toLowerCase() === "roaming" ||
        segs[start + 1].toLowerCase() === "local")
    ) {
      start += 2;
    }
  }

  const trimmed = segs.slice(start);
  return trimmed.length > 0 ? trimmed : segs;
}

/**
 * Universal, zero-hardcoding path disambiguator (VS Code / JetBrains style):
 * For workspaces sharing the same `baseName`, strip their common trailing path
 * suffix and emit the shortest meaningful differing ancestor path for each entry.
 * Never emits bare drive letters (`C:`) and never invents semantic labels.
 *
 * Examples:
 * - `C:\acme\trunk\client` vs `C:\Users\dev\AppData\Roaming\worktree-mgr\workspaces\acme\trunk\client`
 *   -> `acme/trunk` vs `workspaces`
 * - `C:\GitHub\TCER` vs `C:\dev-tools\TCER`
 *   -> `GitHub` vs `dev-tools`
 */
export function buildWorkspaceDisambigHints(
  workspaces: readonly DisambigWorkspaceLike[],
): Map<string, string> {
  const byName = new Map<string, DisambigWorkspaceLike[]>();
  for (const ws of workspaces) {
    const list = byName.get(ws.baseName) ?? [];
    list.push(ws);
    byName.set(ws.baseName, list);
  }

  const hints = new Map<string, string>();
  for (const [, group] of byName.entries()) {
    if (group.length <= 1) continue;

    // Parent segments (everything before the trailing project folder name)
    const parentLists = group.map((w) => {
      const segs = meaningfulPathSegments(
        w.cwd || w.displayName || w.key || "",
      );
      if (
        segs.length > 0 &&
        segs[segs.length - 1].toLowerCase() === w.baseName.toLowerCase()
      ) {
        return segs.slice(0, -1);
      }
      return segs;
    });

    // Compute length of common trailing suffix shared by all entries in `group`
    let commonSuffixLen = 0;
    const minLen = Math.min(...parentLists.map((p) => p.length));
    while (commonSuffixLen < minLen) {
      const refSeg =
        parentLists[0][parentLists[0].length - 1 - commonSuffixLen].toLowerCase();
      if (
        parentLists.every(
          (p) => p[p.length - 1 - commonSuffixLen].toLowerCase() === refSeg,
        )
      ) {
        commonSuffixLen += 1;
      } else {
        break;
      }
    }

    // Extract each entry's differing prefix right before the common suffix
    const prefixes = parentLists.map((p) =>
      p.slice(0, Math.max(0, p.length - commonSuffixLen)),
    );

    // Choose shortest clean label per entry:
    // - If entry has a differing prefix before the common suffix, take its last 1–2 segments
    //   (enough to stay unique across the group).
    // - If entry has NO extra prefix (i.e. it IS the shallower path, like `vg1/trunk/client`),
    //   show its actual parent path (`vg1/trunk`) rather than a drive letter.
    const candidateFor = (i: number, depth: number): string => {
      const pref = prefixes[i];
      if (pref.length > 0) {
        return pref.slice(-depth).join("/");
      }
      const par = parentLists[i];
      if (par.length > 0) {
        return par.slice(-Math.max(2, depth)).join("/");
      }
      const srcs = group[i].sourceLabels ?? [];
      return srcs.length > 0 ? srcs[0] : "";
    };

    let chosen: string[] = group.map((_, i) => candidateFor(i, 1));
    if (new Set(chosen.map((s) => s.toLowerCase())).size < group.length) {
      chosen = group.map((_, i) => candidateFor(i, 2));
    }
    if (new Set(chosen.map((s) => s.toLowerCase())).size < group.length) {
      chosen = group.map((_, i) => candidateFor(i, 3));
    }

    group.forEach((w, i) => {
      const label = chosen[i];
      if (label && !DRIVE_RE.test(label)) {
        hints.set(w.id, label);
      }
    });
  }

  return hints;
}
