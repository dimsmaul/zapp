// Ory Kratos browser flows, run from Zapp's own pages. Pure helpers here; the pages are in kratos-page.tsx.
import { safeReturn } from "./api";

export type FlowType = "login" | "registration" | "verification" | "recovery" | "settings";

type Message = { id: number; text: string; type: "info" | "error" | "success" };
export type KratosNode = {
  type: "input" | "text" | "a" | "img" | "script";
  group: string;
  attributes: {
    name?: string; type?: string; value?: unknown; required?: boolean; disabled?: boolean; autocomplete?: string;
    onclick?: string; onclickTrigger?: string; href?: string; text?: { text: string }; title?: { text: string }; id?: string;
  };
  messages: Message[];
  meta: { label?: { text: string } };
};
export type Flow = {
  id: string;
  return_to?: string;
  state?: string;
  ui: { action: string; method: string; nodes: KratosNode[]; messages?: Message[] };
};

/** Starts a new flow at Kratos. Login and registration come back through `/auth/session`, which turns the Kratos
 * session into a Zapp one and then opens `back`; settings comes back to Zapp's settings page. */
export function browserFlowUrl(kratos: string, type: FlowType, web: string, back: string) {
  const returnTo = type === "settings" ? `${web}/settings` : `${web}/auth/session?return=${encodeURIComponent(safeReturn(back))}`;
  return `${kratos}/self-service/${type}/browser?return_to=${encodeURIComponent(returnTo)}`;
}

/** The JSON Kratos expects: the form's fields, plus the name and value of the button that was pressed. */
export function submitBody(fields: [string, string][], submitter: { name: string; value: string } | null) {
  const body: Record<string, string> = Object.fromEntries(fields);
  if (submitter?.name) body[submitter.name] = submitter.value;
  return body;
}

type ContinueWith = { action: string; flow?: { id: string }; redirect_browser_to?: string };
export type Step = { go: string } | { flow: Flow } | { restart: true } | { error: string };

/** What to do after Kratos answers a submitted flow. `done` is where a finished sign-in goes. */
export function nextStep(type: FlowType, status: number, data: Record<string, unknown>, done: string): Step {
  if (status === 422 && typeof data.redirect_browser_to === "string") return { go: data.redirect_browser_to };
  // Expired flow, or a CSRF problem: start over.
  if (status === 410 || status === 403 || status === 404) return { restart: true };
  // A 400 is usually the flow again, with what to fix. Without one (already signed in at Kratos), go on to Zapp.
  if (status === 400) return data.ui ? { flow: data as unknown as Flow } : { go: done };
  if (status !== 200) return { error: "Sign-in is unavailable. Try again in a moment." };
  const next = (data.continue_with as ContinueWith[] | undefined) ?? [];
  const redirect = next.find((item) => item.action === "redirect_browser_to")?.redirect_browser_to;
  if (redirect) return { go: redirect };
  const verify = next.find((item) => item.action === "show_verification_ui")?.flow?.id;
  if (verify) {
    const back = new URL(done, "http://zapp.invalid").searchParams.get("return") ?? "/";
    return { go: `/auth/verification?flow=${encodeURIComponent(verify)}&return=${encodeURIComponent(safeReturn(back))}` };
  }
  if (type === "login" || type === "registration") return { go: done };
  return { flow: data as unknown as Flow };
}
