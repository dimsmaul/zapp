import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, getRouteApi } from "@tanstack/react-router";
import { Link2, Play, Plus, Save, Square, X } from "lucide-react";
import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import { SectionSkeleton } from "@/components/skeletons";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useSession } from "@/features/auth/session";
import { errorMessage } from "@/lib/api";
import { isDesktop } from "@/lib/desktop";
import { type Header, type Step, getReproduction, updateReproduction } from "./api";
import { DesktopOnly } from "./desktop-only";
import { type StepResult, previewUrl, run } from "./engine";

const route = getRouteApi("/signed-in/guarded/reproduce/$id");

function pathOf(url: string) {
  try {
    const parsed = new URL(url);
    return `${parsed.pathname}${parsed.search}`;
  } catch {
    return url;
  }
}

const statusClass = (status: number | undefined | null) => (status === undefined || status === null ? "text-muted-foreground" : status < 400 ? "text-primary" : "text-destructive");

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="border-b px-4 py-3">
      <h3 className="mb-2 text-xs font-semibold text-muted-foreground uppercase">{title}</h3>
      {children}
    </section>
  );
}

// Borderless key/value table; the key column wraps so long header names never squeeze the value.
function Pairs({ rows }: { rows: Header[] }) {
  if (rows.length === 0) return <p className="text-xs text-muted-foreground">None</p>;
  return (
    <table className="w-full table-fixed border-collapse font-mono text-xs leading-5">
      <colgroup><col className="w-[34%]" /><col /></colgroup>
      <tbody>
        {rows.map((row, index) => (
          <tr key={`${row.name}-${index}`} className="align-top">
            <th scope="row" className="py-0.5 pr-4 text-left font-medium break-words text-muted-foreground">{row.name}</th>
            <td className={`py-0.5 break-all ${row.value === "[REDACTED]" ? "text-muted-foreground italic" : ""}`}>{row.value}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

export function ReproduceDetailPage() {
  const { id } = route.useParams();
  const session = useSession((state) => state.session);
  const token = session?.token ?? "";
  const queryClient = useQueryClient();
  const saved = useQuery({ queryKey: ["reproduction", token, id], queryFn: ({ signal }) => getReproduction(token, id, signal), enabled: Boolean(token && isDesktop), retry: false, staleTime: Infinity, refetchOnWindowFocus: false });
  const [steps, setSteps] = useState<Step[]>([]);
  const [targetOrigin, setTargetOrigin] = useState("");
  const [runError, setRunError] = useState<string | null>(null);
  const [headers, setHeaders] = useState<Header[]>([]);
  const [selected, setSelected] = useState<string>();
  const [results, setResults] = useState<Record<string, StepResult | "running">>({});
  const [running, setRunning] = useState(false);
  const controller = useRef<AbortController>(null);

  useEffect(() => {
    if (!saved.data) return;
    setSteps(saved.data.steps);
    setTargetOrigin(saved.data.targetOrigin);
    setHeaders(saved.data.headers);
    setSelected((current) => current ?? saved.data.steps[0]?.id);
  }, [saved.data]);
  useEffect(() => () => controller.current?.abort(), []);

  // Two JSON.stringify calls over every step: only when the edited values change, not on each run result.
  const dirty = useMemo(() => Boolean(saved.data)
    && JSON.stringify([saved.data?.steps, saved.data?.targetOrigin, saved.data?.headers]) !== JSON.stringify([steps, targetOrigin, headers]),
  [saved.data, steps, targetOrigin, headers]);
  const save = useMutation({
    mutationFn: () => updateReproduction(token, id, { steps, targetOrigin, headers: headers.filter((header) => header.name.trim()) }),
    onSuccess: (result) => queryClient.setQueryData(["reproduction", token, id], result),
  });

  const patchStep = (stepId: string, patch: Partial<Step>) => setSteps((all) => all.map((step) => (step.id === stepId ? { ...step, ...patch } : step)));
  const current = steps.find((step) => step.id === selected);
  const result = current ? results[current.id] : undefined;
  const enabledCount = steps.filter((step) => step.enabled).length;

  async function start() {
    controller.current?.abort();
    const next = new AbortController();
    controller.current = next;
    setResults({});
    setRunError(null);
    setRunning(true);
    try {
      await run(steps, { targetOrigin, headers }, (stepId, outcome) => setResults((all) => ({ ...all, [stepId]: outcome })), next.signal);
    } catch (error) {
      setRunError(errorMessage(error));
    } finally {
      setRunning(false);
    }
  }

  if (!isDesktop) return <div className="p-4 pl-14 sm:p-6 sm:pl-16"><DesktopOnly /></div>;
  if (saved.isPending) return <div className="p-4 pl-14 sm:p-6 sm:pl-16"><SectionSkeleton label="Loading the reproduction" /></div>;
  if (saved.isError) return <div className="p-4 pl-14 sm:p-6 sm:pl-16"><Alert variant="destructive"><AlertDescription>{errorMessage(saved.error)}</AlertDescription></Alert></div>;

  return (
    <section className="flex h-svh min-h-0 w-full flex-col overflow-hidden md:h-[calc(100svh-1rem)]">
      <header className="flex min-h-16 flex-wrap items-center gap-3 border-b py-3 pl-14 pr-4 sm:pl-16 sm:pr-6">
        <div className="min-w-0 flex-1">
          <h1 className="truncate text-xl font-semibold">{saved.data.name}</h1>
          <p className="truncate text-xs text-muted-foreground">
            {saved.data.action || "Recorded action"} · <Link to="/s/$id" params={{ id: saved.data.reportId }} className="underline">open the Zapp</Link>
          </p>
        </div>
        {dirty && <Button variant="outline" disabled={save.isPending} onClick={() => save.mutate()}><Save />Save changes</Button>}
        {running
          ? <Button variant="destructive" onClick={() => controller.current?.abort()}><Square />Stop</Button>
          : <Button disabled={enabledCount === 0} onClick={start}><Play />Run {enabledCount} {enabledCount === 1 ? "call" : "calls"}</Button>}
      </header>
      {save.isError && <div className="px-4 pt-3"><Alert variant="destructive"><AlertDescription>{errorMessage(save.error)}</AlertDescription></Alert></div>}
      {runError && <div className="px-4 pt-3"><Alert variant="destructive"><AlertDescription>{runError}</AlertDescription></Alert></div>}

      <div className="grid gap-3 border-b px-4 py-3 sm:grid-cols-[minmax(0,1fr)_minmax(0,2fr)] sm:px-6">
        <label className="grid gap-1 text-xs text-muted-foreground">
          Send to (leave empty to use the recorded server)
          <Input value={targetOrigin} placeholder="http://localhost:8080" spellCheck={false} onChange={(event) => setTargetOrigin(event.target.value)} />
        </label>
        <div className="grid gap-1 text-xs text-muted-foreground">
          <span>Header overrides. Hidden headers such as Authorization or Cookie must be filled in here.</span>
          <div className="grid gap-1.5">
            {headers.map((header, index) => (
              <div key={index} className="flex gap-1.5">
                <Input aria-label="Header name" className="w-40" placeholder="Authorization" value={header.name} spellCheck={false}
                  onChange={(event) => setHeaders((all) => all.map((item, position) => (position === index ? { ...item, name: event.target.value } : item)))} />
                <Input aria-label="Header value" className="min-w-0 flex-1" placeholder="Bearer …" value={header.value} spellCheck={false}
                  onChange={(event) => setHeaders((all) => all.map((item, position) => (position === index ? { ...item, value: event.target.value } : item)))} />
                <Button variant="ghost" size="icon-sm" aria-label="Remove header" onClick={() => setHeaders((all) => all.filter((_, position) => position !== index))}><X /></Button>
              </div>
            ))}
            <Button variant="outline" size="xs" className="w-fit" onClick={() => setHeaders((all) => [...all, { name: "", value: "" }])}><Plus />Add header</Button>
          </div>
        </div>
      </div>

      <div className="grid min-h-0 flex-1 md:grid-cols-[minmax(18rem,26rem)_minmax(0,1fr)]">
        <ol className="min-h-0 overflow-x-hidden overflow-y-auto border-b md:border-r md:border-b-0" aria-label="API calls">
          {steps.map((step, index) => {
            const outcome = results[step.id];
            const shown = outcome && outcome !== "running" ? outcome.status : undefined;
            return (
              <li key={step.id} className={`flex items-center gap-2 border-b px-3 py-2 ${step.id === selected ? "bg-muted" : ""} ${step.enabled ? "" : "opacity-50"}`}>
                <input type="checkbox" aria-label={`Include call ${index + 1}`} checked={step.enabled} onChange={(event) => patchStep(step.id, { enabled: event.target.checked })} />
                <button type="button" className="grid min-w-0 flex-1 grid-cols-[minmax(0,1fr)] gap-0.5 text-left" onClick={() => setSelected(step.id)}>
                  <span className="flex min-w-0 items-center gap-2 font-mono text-xs">
                    <span className="w-12 shrink-0 font-semibold">{step.method}</span>
                    <span className="truncate">{pathOf(step.url)}</span>
                  </span>
                  <span className="flex min-w-0 items-center gap-2 overflow-hidden text-[11px] whitespace-nowrap text-muted-foreground">
                    <span>#{index + 1} · +{((step.offsetMs - Math.min(...steps.map((item) => item.offsetMs))) / 1000).toFixed(1)}s</span>
                    <span>recorded {step.status ?? "—"}</span>
                    {step.bindings.length > 0 && <span className="inline-flex items-center gap-0.5"><Link2 className="size-3" />{step.bindings.length}</span>}
                    {outcome === "running" && <span>running…</span>}
                    {outcome && outcome !== "running" && <span className={statusClass(shown)}>{outcome.error ? "failed" : `now ${shown}`}{outcome.ms !== undefined && ` · ${outcome.ms} ms`}</span>}
                  </span>
                </button>
              </li>
            );
          })}
        </ol>

        <div className="min-h-0 overflow-auto">
          {!current && <p className="p-4 text-sm text-muted-foreground">Select a call to see its details.</p>}
          {current && (
            <>
              <Section title="Request">
                <p className="font-mono text-xs break-all"><span className="font-semibold">{current.method}</span> {previewUrl(current.url, targetOrigin)}</p>
              </Section>
              {current.bindings.length > 0 && (
                <Section title="Taken from earlier responses">
                  <ul className="grid gap-1 text-xs">
                    {current.bindings.map((binding, index) => (
                      <li key={index} className="flex items-center gap-2">
                        <span className="min-w-0 flex-1 font-mono break-all">
                          <span className="text-muted-foreground">#{steps.findIndex((step) => step.id === binding.from) + 1}</span> {binding.path.join(".")} → replaces <span className="text-muted-foreground">{binding.original}</span>
                        </span>
                        <Button variant="ghost" size="icon-sm" aria-label="Keep the recorded value instead"
                          onClick={() => patchStep(current.id, { bindings: current.bindings.filter((_, position) => position !== index) })}><X /></Button>
                      </li>
                    ))}
                  </ul>
                </Section>
              )}
              <Section title={`Headers (${current.headers.length})`}><Pairs rows={current.headers} /></Section>
              <Section title="Body">
                {current.bodyNote && <p className="mb-2 text-xs text-muted-foreground">{current.bodyNote} Type the body below to send one.</p>}
                <textarea
                  aria-label="Request body" spellCheck={false} rows={Math.min(14, Math.max(4, current.body.split("\n").length + 1))}
                  className="w-full rounded-md border bg-background p-2 font-mono text-xs leading-5"
                  value={current.body} onChange={(event) => patchStep(current.id, { body: event.target.value })}
                />
              </Section>
              <Section title="Last run">
                {!result && <p className="text-xs text-muted-foreground">Not run yet.</p>}
                {result === "running" && <p className="text-xs text-muted-foreground">Running…</p>}
                {result && result !== "running" && (
                  <div className="grid gap-2 text-xs">
                    <p className="font-mono">
                      {result.error ? <span className="text-destructive">{result.error}</span> : <span className={statusClass(result.status)}>{result.status}</span>}
                      {result.ms !== undefined && <span className="text-muted-foreground"> · {result.ms} ms</span>}
                    </p>
                    {result.notes.map((note, index) => <p key={index} className="text-muted-foreground">{note}</p>)}
                    {result.body && <pre className="max-h-96 overflow-auto rounded-md bg-muted/50 p-2 font-mono leading-5 break-all whitespace-pre-wrap">{result.body}</pre>}
                  </div>
                )}
              </Section>
            </>
          )}
        </div>
      </div>
    </section>
  );
}
