import {
  Link,
  Outlet,
  createRootRoute,
  createRoute,
  createRouter,
  lazyRouteComponent,
  redirect,
} from "@tanstack/react-router";
import { SectionSkeleton } from "@/components/skeletons";
import { Button } from "@/components/ui/button";
import { Empty, EmptyContent, EmptyHeader, EmptyTitle } from "@/components/ui/empty";
import { safeReturn } from "@/features/auth/api";
import { isActive, useSession } from "@/features/auth/session";

const root = createRootRoute({
  component: Outlet,
  notFoundComponent: () => (
    <main className="mx-auto max-w-xl p-6">
      <Empty>
        <EmptyHeader><EmptyTitle>Page not found</EmptyTitle></EmptyHeader>
        <EmptyContent><Button asChild><Link to="/">Back to Zapp</Link></Button></EmptyContent>
      </Empty>
    </main>
  ),
});

const index = createRoute({
  getParentRoute: () => root,
  path: "/",
  beforeLoad: () => {
    const { session } = useSession.getState();
    if (!isActive(session)) throw redirect({ to: "/login" });
    throw redirect({ to: session.workspaceId ? "/reports" : "/workspaces" });
  },
});

const login = createRoute({
  getParentRoute: () => root,
  path: "/login",
  // ref=extension: the Zapp extension opened this page to sign in; state comes back to it.
  // next: a page to return to after signing in (only recording links use it).
  // error: why an SSO sign-in came back without signing in (one of a fixed set of codes).
  // signed_out: just signed out, so do not sign straight back in through a Kratos session.
  validateSearch: (search: Record<string, unknown>): { ref?: string; state?: string; next?: string; error?: string; signed_out?: boolean } => ({
    ref: typeof search.ref === "string" ? search.ref : undefined,
    state: typeof search.state === "string" ? search.state : undefined,
    next: typeof search.next === "string" && /^\/r\/[\w-]{1,128}$/.test(search.next) ? search.next : undefined,
    error: typeof search.error === "string" ? search.error : undefined,
    signed_out: search.signed_out === 1 || search.signed_out === "1" || search.signed_out === true ? true : undefined,
  }),
  component: lazyRouteComponent(() => import("@/features/auth/page"), "AuthPage"),
});

// The SSO callback sends the browser here with a one-time code and the page to return to.
const ssoLogin = createRoute({
  getParentRoute: () => root,
  path: "/login/sso",
  validateSearch: (search: Record<string, unknown>): { code?: string; back: string } => ({
    code: typeof search.code === "string" ? search.code : undefined,
    back: safeReturn(search.return),
  }),
  component: lazyRouteComponent(() => import("@/features/auth/sso-page"), "SsoPage"),
});

// Ory Kratos flows on Zapp's own pages. Kratos sends the browser to these with ?flow=<id>.
const kratosFlow = createRoute({
  getParentRoute: () => root,
  path: "/auth/$type",
  beforeLoad: ({ params }) => {
    if (!["login", "registration", "verification", "recovery", "settings"].includes(params.type)) throw redirect({ to: "/login" });
  },
  validateSearch: (search: Record<string, unknown>): { flow?: string; back: string } => ({
    flow: typeof search.flow === "string" ? search.flow : undefined,
    back: safeReturn(search.return),
  }),
  component: lazyRouteComponent(() => import("@/features/auth/kratos-page"), "KratosFlowPage"),
});

const kratosError = createRoute({
  getParentRoute: () => root,
  path: "/auth/error",
  validateSearch: (search: Record<string, unknown>): { id?: string } => ({ id: typeof search.id === "string" ? search.id : undefined }),
  component: lazyRouteComponent(() => import("@/features/auth/kratos-page"), "KratosErrorPage"),
});

// Where Kratos sends the browser after signing in.
const kratosSession = createRoute({
  getParentRoute: () => root,
  path: "/auth/session",
  validateSearch: (search: Record<string, unknown>): { back: string } => ({ back: safeReturn(search.return) }),
  component: lazyRouteComponent(() => import("@/features/auth/kratos-page"), "KratosSessionPage"),
});

// The app's sidebar. It wraps every page of the signed-in app and a Zapp's own page, so it stays mounted
// (same open/collapsed state) when you move between them. Signed-out visitors of a shared Zapp get no sidebar.
const signedIn = createRoute({
  getParentRoute: () => root,
  id: "signed-in",
  component: lazyRouteComponent(() => import("./workspace-layout"), "AppShell"),
});

// Pages that need an account.
const guarded = createRoute({
  getParentRoute: () => signedIn,
  id: "guarded",
  component: Outlet,
  beforeLoad: () => {
    if (!isActive(useSession.getState().session)) throw redirect({ to: "/login" });
  },
});

const workspaces = createRoute({
  getParentRoute: () => guarded,
  path: "/workspaces",
  component: lazyRouteComponent(() => import("@/features/workspaces/page"), "WorkspacesPage"),
});

const workspaceSettings = createRoute({
  getParentRoute: () => guarded,
  path: "/workspace/settings",
  beforeLoad: () => {
    if (!useSession.getState().session?.workspaceId) throw redirect({ to: "/workspaces" });
  },
  component: lazyRouteComponent(() => import("@/features/workspaces/settings-page"), "WorkspaceSettingsPage"),
});

const settings = createRoute({
  getParentRoute: () => guarded,
  path: "/settings",
  component: lazyRouteComponent(() => import("@/features/settings/page"), "SettingsPage"),
});

const invite = createRoute({
  getParentRoute: () => root,
  path: "/invite/$token",
  component: lazyRouteComponent(() => import("@/features/workspaces/invite-page"), "InvitePage"),
});

const folders = createRoute({
  getParentRoute: () => guarded,
  path: "/folders",
  beforeLoad: () => {
    if (!useSession.getState().session?.workspaceId) throw redirect({ to: "/workspaces" });
  },
  component: lazyRouteComponent(() => import("@/features/folders/page"), "FoldersPage"),
});

const folderDetail = createRoute({
  getParentRoute: () => guarded,
  path: "/folders/$id",
  beforeLoad: () => {
    if (!useSession.getState().session?.workspaceId) throw redirect({ to: "/workspaces" });
  },
  component: lazyRouteComponent(() => import("@/features/reports/page"), "FolderPage"),
});

const recordingLinks = createRoute({
  getParentRoute: () => guarded,
  path: "/recording-links",
  beforeLoad: () => {
    if (!useSession.getState().session?.workspaceId) throw redirect({ to: "/workspaces" });
  },
  component: lazyRouteComponent(() => import("@/features/recording-links/page"), "RecordingLinksPage"),
});

const reproduce = createRoute({
  getParentRoute: () => guarded,
  path: "/reproduce",
  beforeLoad: () => {
    if (!useSession.getState().session?.workspaceId) throw redirect({ to: "/workspaces" });
  },
  component: lazyRouteComponent(() => import("@/features/reproductions/page"), "ReproducePage"),
});

const reproduceDetail = createRoute({
  getParentRoute: () => guarded,
  path: "/reproduce/$id",
  beforeLoad: () => {
    if (!useSession.getState().session?.workspaceId) throw redirect({ to: "/workspaces" });
  },
  component: lazyRouteComponent(() => import("@/features/reproductions/detail-page"), "ReproduceDetailPage"),
});

// A recording link. Signing in first is part of the flow, then it comes back here.
const record = createRoute({
  getParentRoute: () => root,
  path: "/r/$token",
  beforeLoad: ({ params }) => {
    if (!isActive(useSession.getState().session)) throw redirect({ to: "/login", search: { next: `/r/${params.token}` } });
  },
  component: lazyRouteComponent(() => import("@/features/recording-links/record-page"), "RecordPage"),
});

const reports = createRoute({
  getParentRoute: () => guarded,
  path: "/reports",
  beforeLoad: () => {
    if (!useSession.getState().session?.workspaceId) throw redirect({ to: "/workspaces" });
  },
  component: lazyRouteComponent(() => import("@/features/reports/page"), "ReportsPage"),
});

const share = createRoute({
  getParentRoute: () => signedIn,
  path: "/s/$id",
  remountDeps: ({ params }) => params.id,
  component: lazyRouteComponent(() => import("@/features/reports/share-page"), "SharePage"),
});

export const router = createRouter({
  routeTree: root.addChildren([index, login, ssoLogin, kratosSession, kratosError, kratosFlow, invite, record, signedIn.addChildren([guarded.addChildren([workspaces, workspaceSettings, settings, reports, folders, folderDetail, recordingLinks, reproduce, reproduceDetail]), share])]),
  defaultPreload: "intent",
  // Shown while a lazily loaded page is still being fetched.
  defaultPendingComponent: () => <div className="p-4 sm:p-6 lg:p-8"><SectionSkeleton label="Loading the page" /></div>,
});

declare module "@tanstack/react-router" {
  interface Register {
    router: typeof router;
  }
}
