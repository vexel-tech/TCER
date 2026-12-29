import type { ReactNode } from "react";
import { Copy, Download } from "lucide-react";
import { MarkdownBlock, copyToClipboardToast } from "@tcer/ui";

function fmtTs(ts: number | null | undefined): string {
  if (!ts) return "";
  const d = new Date(ts);
  if (Number.isNaN(d.getTime())) return "";
  return d.toLocaleTimeString("zh-CN", {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}

interface MessageProps {
  text: string;
  timestamp?: number | null;
  activeMatch?: boolean;
  telemetry?: ReactNode;
}

function MessageActions({ text, onExport, label }: {
  text: string;
  onExport?: () => void;
  label: string;
}) {
  return (
    <span className="tcer-message-actions">
      <button
        type="button"
        className="icon-btn"
        aria-label={label}
        title={label}
        onClick={() => void copyToClipboardToast(text, `已${label}`)}
      >
        <Copy size={14} />
      </button>
      {onExport && (
        <button
          type="button"
          className="icon-btn"
          aria-label="导出本轮"
          title="导出本轮"
          onClick={onExport}
        >
          <Download size={14} />
        </button>
      )}
    </span>
  );
}

export function UserMessage({
  text, turn, timestamp, activeMatch, telemetry, onExport,
}: MessageProps & { turn: number; onExport?: () => void }) {
  return (
    <article className="tcer-user-turn" aria-label={`用户提问 U${turn + 1}`}>
      <div className="tcer-user-bubble" data-match={activeMatch}>{text}</div>
      <div className="tcer-message-meta">
        <MessageActions text={text} label="复制提问" onExport={onExport} />
        {telemetry}
        <span className="tcer-message-stamp tcer-num">
          U{turn + 1}
          {timestamp != null && <span>{fmtTs(timestamp)}</span>}
        </span>
      </div>
    </article>
  );
}

export function AssistantMessage({
  text, timestamp, activeMatch, telemetry,
}: MessageProps) {
  return (
    <article className="tcer-assistant-turn" aria-label="助手回复" data-match={activeMatch}>
      <MarkdownBlock text={text} />
      <div className="tcer-message-meta">
        <span className="tcer-message-stamp">
          助手回复
          {timestamp != null && <span className="tcer-num">{fmtTs(timestamp)}</span>}
          <MessageActions text={text} label="复制回复" />
        </span>
        {telemetry}
      </div>
    </article>
  );
}
