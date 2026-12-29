import type { OrchestrationUnit, ProjectEntryDto, SessionMeta, SessionReport } from "@tcer/ui";

export interface SidebarSession {
  meta: SessionMeta;
  models: string[];
  units: OrchestrationUnit[];
}

interface SearchWorkspace {
  baseName: string;
  parentHint: string | null;
  memberEntries: ProjectEntryDto[];
}

export function sidebarSession(report: SessionReport): SidebarSession {
  return {
    meta: report.meta,
    models: [...new Set([...report.usage.models, ...Object.keys(report.usage.per_model ?? {})])],
    units: report.orchestration?.units ?? [],
  };
}

function normalize(value: string) {
  return value.toLowerCase().replaceAll("\\", "/");
}

export function searchTerms(query: string): string[] {
  return normalize(query).trim().split(/\s+/).filter(Boolean);
}

// Match every term against the same session or its own project. In a
// multi-source workspace, Claude's label must not qualify a Codex row.
export function workspaceMatcher(ws: SearchWorkspace, terms: string[]) {
  const project = [ws.baseName, ws.parentHint ?? ""].map(normalize);
  const remaining = terms.filter((term) => !project.some((s) => s.includes(term)));
  const entries = ws.memberEntries.map(({ project_ref: ref, source_label, icon_key }) => {
    const label = normalize(source_label);
    const fields = [
      ref.display_name, ref.key, ref.cwd, ref.path, ref.config_root, ref.source, icon_key,
      label, label.replace(/\s+/g, ""),
    ].map((value) => normalize(value ?? ""));
    return {
      source: ref.source,
      root: ref.path && normalize(ref.path).replace(/\/+$/, "") + "/",
      missing: remaining.filter((term) => !fields.some((s) => s.includes(term))),
    };
  });

  return {
    projectMatches: !remaining.length || entries.some((entry) => !entry.missing.length),
    matches({ meta, models, units }: SidebarSession) {
      if (!remaining.length) return true;
      const own = entries.filter((e) => e.source === meta.source);
      const entry = own.length > 1
        ? own.find((e) => e.root && normalize(meta.path).startsWith(e.root))
        : own[0];
      const missing = entry?.missing ?? remaining;
      if (!missing.length) return true;
      const values = [
        meta.title, meta.session_id, meta.source, meta.cwd, meta.path,
        ...models.flatMap((model) => [model, model.replace(/(\d)-(?=\d)/g, "$1.")]),
        ...units.flatMap((u) => [
          u.title, u.model, u.driver, u.provider_key, u.provider_instance_id, u.unit_id,
          u.native_ref?.native_id,
        ]),
      ].map((s) => normalize(s ?? ""));
      return missing.every((term) => values.some((s) => s.includes(term)));
    },
  };
}
