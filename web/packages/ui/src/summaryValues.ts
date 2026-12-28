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
