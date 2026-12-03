import { Info } from "lucide-react";
import { EmptyState } from "@/components/empty-state";
import type { Diagnosis, Environment } from "./api";
import { clock } from "./player";

// Plain dateStyle/timeStyle plus a time zone is fine. Adding options such as timeZoneName throws a TypeError when
// this module loads, which takes the whole report page down.
const utcFormat = new Intl.DateTimeFormat("en-GB", { dateStyle: "long", timeStyle: "long", timeZone: "UTC" });
const clockFormat = new Intl.DateTimeFormat("en-GB", { hour: "2-digit", minute: "2-digit", hourCycle: "h23", timeZone: "UTC" });

function join(...parts: (string | number | undefined)[]) {
  return parts.filter((part) => part !== undefined && part !== "").join(" ");
}

/** "GMT+7", "GMT-3:30". */
function gmt(offsetMinutes: number) {
  const sign = offsetMinutes < 0 ? "-" : "+";
  const hours = Math.floor(Math.abs(offsetMinutes) / 60);
  const minutes = Math.abs(offsetMinutes) % 60;
  return `GMT${sign}${hours}${minutes ? `:${String(minutes).padStart(2, "0")}` : ""}`;
}

/** The capture time in UTC, with the clock time where it was recorded when the extension reported its offset. */
function timestamp(environment: Environment, createdAt: string) {
  const moment = new Date(environment.capturedAt ?? createdAt);
  if (Number.isNaN(moment.getTime())) return undefined;
  const utc = utcFormat.format(moment);
  if (environment.utcOffsetMinutes === undefined) return utc;
  const local = clockFormat.format(new Date(moment.getTime() + environment.utcOffsetMinutes * 60_000));
  return `${utc} (${local} ${gmt(environment.utcOffsetMinutes)} where it was recorded)`;
}

/** What went wrong, from the server's summary. Times jump the video there when there is one. */
function DiagnosisList({ summary, onSeek }: { summary: Diagnosis; onSeek?: (seconds: number) => void }) {
  const { failedStep, firstError, failures, lastAction } = summary;
  if (!failedStep && !firstError && failures.length === 0) return null;
  const at = (moment: { offsetMs: number }) => {
    const time = clock(moment.offsetMs / 1000);
    return onSeek
      ? <button type="button" className="h-fit shrink-0 font-mono text-xs text-muted-foreground underline underline-offset-4" onClick={() => onSeek(moment.offsetMs / 1000)}>{time}</button>
      : <span className="shrink-0 font-mono text-xs text-muted-foreground">{time}</span>;
  };
  const item = "flex gap-2 py-1 text-sm [overflow-wrap:anywhere]";
  return (
    <section className="grid gap-1 border-b px-4 py-3" aria-label="What went wrong">
      <h3 className="text-xs text-muted-foreground">What went wrong</h3>
      {failedStep && <p className={item}>{at(failedStep)}<span>Step failed: {failedStep.label}{failedStep.message && <span className="block text-muted-foreground">{failedStep.message}</span>}</span></p>}
      {firstError && (
        <p className={item}>{at(firstError)}<span>
          {summary.consoleErrors === 1 ? "Console error" : `First of ${summary.consoleErrors} console errors`}: {firstError.message}
        </span></p>
      )}
      {failures.map((failure) => (
        <p key={failure.eventId} className={item}>{at(failure)}<span>{[failure.method, failure.status ?? "failed", failure.url].filter(Boolean).join(" ")}</span></p>
      ))}
      {summary.failedRequests > failures.length && <p className="text-xs text-muted-foreground">{summary.failedRequests - failures.length} more failed requests in the Network tab.</p>}
      {lastAction && <p className={item}>{at(lastAction)}<span>Last action before it: {lastAction.label ?? "unlabelled"}</span></p>}
    </section>
  );
}

/** The Info tab: what went wrong, then when, where and on what the Zapp was recorded. */
export function InfoPanel({ environment, createdAt, summary, onSeek }: {
  environment: Environment | null; createdAt: string; summary?: Diagnosis | null; onSeek?: (seconds: number) => void;
}) {
  const diagnosis = summary && <DiagnosisList summary={summary} onSeek={onSeek} />;
  if (!environment) {
    return (<>
      {diagnosis}
      <EmptyState icon={Info} title="No device information" description="This Zapp was recorded before device details were captured, or without the extension." className="m-4" />
    </>);
  }
  const rows: [string, React.ReactNode][] = [
    ["Timestamp", timestamp(environment, createdAt)],
    // The country is estimated from the device's time zone, not from an IP address.
    ["Location", [environment.country, environment.timezone, environment.language].filter(Boolean).join(" · ")],
    ["OS", join(environment.os, environment.architecture ? `(${environment.architecture})` : undefined, environment.osVersion)],
    ["Browser", join(environment.browser, environment.browserVersion)],
    ["Window size", environment.windowWidth && environment.windowHeight ? `${environment.windowWidth}x${environment.windowHeight}` : undefined],
    // The URL comes from the capture, so only http(s) becomes a link (not javascript: or data:).
    ["URL", environment.url && (/^https?:\/\//i.test(environment.url)
      ? <a href={environment.url} target="_blank" rel="noopener noreferrer" className="break-all underline underline-offset-4">{environment.url}</a>
      : <span className="break-all">{environment.url}</span>
    )],
    ["Page title", environment.title],
  ];
  return (<>
    {diagnosis}
    <dl className="grid divide-y px-4">
      {rows.filter(([, value]) => value).map(([label, value]) => (
        <div key={label} className="grid gap-0.5 py-3">
          <dt className="text-xs text-muted-foreground">{label}</dt>
          <dd className="text-sm">{value}</dd>
        </div>
      ))}
    </dl>
  </>);
}
