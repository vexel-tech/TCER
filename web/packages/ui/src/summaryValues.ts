import type { ReportEnvelopeDto } from "./types";

type Summary = Pick<ReportEnvelopeDto, "display_values" | "metering_badge">;

/** Keep Rust's precision and unsupported labels on every summary surface. */
export function meteredText(summary: Summary, key: "cost" | "total_tokens"): string {
  const value = summary.display_values[key] ?? "-";
  if (summary.metering_badge.kind === "unmetered") return "不适用";
  if (value === "-" || value === "不适用") return value;
  return summary.metering_badge.kind === "lower_bound" ? `≥ ${value}` : value;
}

export function netLinesText(summary: Summary, unit = true): string {
  const value = summary.display_values.net_loc ?? "-";
  if (value === "-" || value === "不适用") return value;
  const sign = /^[1-9]/.test(value) ? "+" : "";
  return `${sign}${value}${unit ? " 行" : ""}`;
}

/** A display label only. Keep the task cohort and all measurements from Rust. */
export function isClaudeCommandOnly(env: ReportEnvelopeDto): boolean {
  const { meta, usage } = env.report;
  return meta.source === "claude" && usage.slash_command_count > 0 &&
    usage.user_msgs === 0 && usage.assistant_msgs === 0 &&
    usage.empty_usage_skipped === 0 && env.raw_values.total_tokens === 0;
}

/** Some readers know the model name even when there is no per-model usage. */
export function overviewModelIds(sessions: readonly ReportEnvelopeDto[]): string[] {
  const ids = new Set<string>();
  for (const { report: { usage } } of sessions) {
    for (const id of usage.models) ids.add(id);
    for (const id of Object.keys(usage.per_model)) ids.add(id);
  }
  return [...ids].filter((id) => id.trim() && id !== "<synthetic>");
}
