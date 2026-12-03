import { useQueryClient } from "@tanstack/react-query";
import { Link, useParams, useSearch } from "@tanstack/react-router";
import { type FormEvent, type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Field, FieldDescription, FieldGroup, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { errorMessage } from "@/lib/api";
import { exchangeKratos, useAuthConfig } from "./api";
import { type Flow, type FlowType, type KratosNode, browserFlowUrl, nextStep, submitBody } from "./kratos";
import { useSession } from "./session";
import { AuthShowcase } from "./showcase";

const titles: Record<FlowType, [string, string]> = {
  login: ["Welcome back", "Sign in to your Zapp workspaces and reports."],
  registration: ["Create an account", "Start capturing bugs with your team."],
  verification: ["Verify your email", "Enter the code we sent to your email."],
  recovery: ["Reset your password", "We will email you a code to sign in and set a new password."],
  settings: ["Account security", "Change your password."],
};

/** Same frame as the sign-in page: the picture on the left, the form on the right. */
function AuthFrame({ title, caption, children, footer }: { title: string; caption?: string; children: ReactNode; footer?: ReactNode }) {
  return (
    <main className="relative grid min-h-svh gap-3 bg-sidebar p-3 lg:grid-cols-2">
      <AuthShowcase />
      <section className="flex min-h-[calc(100svh-1.5rem)] flex-col p-4 sm:p-8">
        <a href="/" className="flex w-fit items-center gap-2 text-lg font-semibold lg:hidden">
          <img src="/logo.svg" alt="" className="size-8" />Zapp
        </a>
        <div className="mx-auto grid w-full max-w-sm flex-1 content-center gap-8 py-10">
          <div className="grid gap-2 text-center">
            <h1 className="text-3xl font-semibold tracking-tight">{title}</h1>
            {caption && <p className="text-muted-foreground">{caption}</p>}
          </div>
          {children}
        </div>
        {footer && <p className="text-sm text-muted-foreground">{footer}</p>}
      </section>
    </main>
  );
}

function Messages({ messages }: { messages?: { id: number; text: string; type: string }[] }) {
  return messages?.map((message) => (
    <Alert key={message.id} variant={message.type === "error" ? "destructive" : "default"}><AlertDescription>{message.text}</AlertDescription></Alert>
  ));
}

/** One of Kratos' UI nodes as a field, a button, or a line of text. Passkey and script nodes are left out. */
function Node({ node }: { node: KratosNode }) {
  const { attributes: a, meta, messages } = node;
  if (node.type === "text") return <p className="text-sm">{a.text?.text}</p>;
  if (node.type === "a") return <a className="text-sm underline underline-offset-4" href={a.href}>{a.title?.text}</a>;
  if (node.type !== "input" || a.onclick || a.onclickTrigger) return null;
  const value = typeof a.value === "string" || typeof a.value === "number" ? String(a.value) : undefined;
  if (a.type === "hidden") return <input type="hidden" name={a.name} defaultValue={value} />;
  if (a.type === "submit" || a.type === "button") {
    return <Button type="submit" name={a.name} value={value} disabled={a.disabled} variant={node.group === "code" && a.name === "email" ? "outline" : "default"}>{meta.label?.text ?? "Continue"}</Button>;
  }
  const id = `kratos-${a.name}`;
  return (
    <Field>
      <FieldLabel htmlFor={id}>{meta.label?.text ?? a.name}</FieldLabel>
      <Input id={id} name={a.name} type={a.type} defaultValue={value} required={a.required} disabled={a.disabled} autoComplete={a.autocomplete} />
      {messages.map((message) => <FieldDescription key={message.id} className={message.type === "error" ? "text-destructive" : undefined}>{message.text}</FieldDescription>)}
    </Field>
  );
}

/** A Kratos flow (login, registration, verification, recovery, settings) on Zapp's own page. Without a `flow` id it
 * starts one at Kratos, which sends the browser back here with it. */
export function KratosFlowPage() {
  const { type } = useParams({ from: "/auth/$type" }) as { type: FlowType };
  const { flow: flowId, back } = useSearch({ from: "/auth/$type" });
  const kratos = useAuthConfig().data?.kratos?.url;
  const [flow, setFlow] = useState<Flow | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const restart = useCallback(() => {
    if (kratos) window.location.assign(browserFlowUrl(kratos, type, window.location.origin, back));
  }, [kratos, type, back]);

  useEffect(() => {
    if (!kratos) return;
    if (!flowId) return restart();
    setFlow(null);
    fetch(`${kratos}/self-service/${type}/flows?id=${encodeURIComponent(flowId)}`, { credentials: "include", headers: { Accept: "application/json" } })
      .then(async (response) => {
        if (response.ok) return setFlow(await response.json());
        if ([403, 404, 410].includes(response.status)) return restart();
        setError("Sign-in is unavailable. Try again in a moment.");
      }, () => setError("Sign-in is unavailable. Try again in a moment."));
  }, [kratos, type, flowId, restart]);

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!flow) return;
    const submitter = (event.nativeEvent as SubmitEvent).submitter as HTMLButtonElement | null;
    const fields = [...new FormData(event.currentTarget).entries()].map(([key, value]) => [key, String(value)] as [string, string]);
    setBusy(true);
    try {
      const response = await fetch(flow.ui.action, {
        method: flow.ui.method, credentials: "include",
        headers: { Accept: "application/json", "Content-Type": "application/json" },
        body: JSON.stringify(submitBody(fields, submitter?.name ? { name: submitter.name, value: submitter.value } : null)),
      });
      const data = await response.json().catch(() => ({}));
      const done = flow.return_to ?? `/auth/session?return=${encodeURIComponent(back)}`;
      const step = nextStep(type, response.status, data, done);
      if ("go" in step) window.location.assign(step.go);
      else if ("flow" in step) setFlow(step.flow);
      else if ("restart" in step) restart();
      else setError(step.error);
    } catch {
      setError("Sign-in is unavailable. Try again in a moment.");
    } finally {
      setBusy(false);
    }
  }

  const [title, caption] = titles[type] ?? titles.login;
  const carry = `return=${encodeURIComponent(back)}`;
  const footer = type === "login" ? <>New to Zapp? <a className="font-medium text-foreground underline underline-offset-4" href={`/auth/registration?${carry}`}>Create an account</a> · <a className="underline underline-offset-4" href={`/auth/recovery?${carry}`}>Forgot password?</a></>
    : type === "registration" ? <>Already have an account? <a className="font-medium text-foreground underline underline-offset-4" href={`/auth/login?${carry}`}>Sign in</a></>
    : <a className="underline underline-offset-4" href={`/login?${carry}`}>Back to sign-in</a>;
  return (
    <AuthFrame title={title} caption={caption} footer={footer}>
      {error ? <Alert variant="destructive"><AlertDescription>{error}</AlertDescription></Alert> : !flow ? <p className="text-center text-muted-foreground">Loading…</p> : (
        <form onSubmit={(event) => void submit(event)}>
          <FieldGroup>
            <Messages messages={flow.ui.messages} />
            {flow.ui.nodes.map((node, index) => <Node key={`${node.attributes.name ?? node.type}-${node.group}-${index}`} node={node} />)}
            {busy && <p className="text-sm text-muted-foreground">Working…</p>}
          </FieldGroup>
        </form>
      )}
    </AuthFrame>
  );
}

/** Kratos' error page (`/auth/error?id=`). */
export function KratosErrorPage() {
  const { id } = useSearch({ from: "/auth/error" });
  const kratos = useAuthConfig().data?.kratos?.url;
  const [message, setMessage] = useState("Something went wrong while signing in.");
  useEffect(() => {
    if (!kratos || !id) return;
    fetch(`${kratos}/self-service/errors?id=${encodeURIComponent(id)}`, { credentials: "include", headers: { Accept: "application/json" } })
      .then((response) => response.json())
      .then((data) => { if (typeof data?.error?.message === "string") setMessage(data.error.message); }, () => {});
  }, [kratos, id]);
  return (
    <AuthFrame title="Sign-in problem">
      <Alert variant="destructive"><AlertDescription>{message}</AlertDescription></Alert>
      <Button asChild variant="outline"><Link to="/login">Back to sign-in</Link></Button>
    </AuthFrame>
  );
}

/** Where Kratos sends the browser after signing in: turns the Kratos session into a Zapp session, then opens
 * where the sign-in started (the extension handoff included). */
export function KratosSessionPage() {
  const { back } = useSearch({ from: "/auth/session" });
  const queryClient = useQueryClient();
  const setSession = useSession((state) => state.setSession);
  const [error, setError] = useState<unknown>(null);
  const started = useRef(false);
  useEffect(() => {
    if (started.current) return;
    started.current = true;
    exchangeKratos().then((session) => {
      queryClient.clear();
      setSession(session);
      window.location.replace(back);
    }, setError);
  }, [back, queryClient, setSession]);
  return (
    <AuthFrame title={error ? "Sign-in problem" : "Signing you in…"}>
      {Boolean(error) && <>
        <Alert variant="destructive"><AlertDescription>{errorMessage(error)}</AlertDescription></Alert>
        <Button asChild variant="outline"><Link to="/login">Back to sign-in</Link></Button>
      </>}
    </AuthFrame>
  );
}
