import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, Outlet, useLocation, useNavigate } from "@tanstack/react-router";
import { ChevronsUpDown, Folder, Link2, LogOut, Moon, Plus, Repeat, Settings, SlidersHorizontal, Video } from "lucide-react";
import { type FormEvent, useState } from "react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Field, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarHeader,
  SidebarInset,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarProvider,
  SidebarTrigger,
  useSidebar,
} from "@/components/ui/sidebar";
import { TooltipProvider } from "@/components/ui/tooltip";
import { logout } from "@/features/auth/api";
import { useSession } from "@/features/auth/session";
import { createWorkspace, listWorkspaces, selectWorkspace } from "@/features/workspaces/api";
import { errorMessage } from "@/lib/api";
import { IS_BETA, VERSION } from "@/lib/version";
import { type Theme, setTheme, useTheme } from "@/lib/theme";

// Labels fade out while the sidebar narrows and are clipped by the button, instead of popping out of
// the layout (display: none) or wrapping onto a second line mid-animation.
const label = "whitespace-nowrap transition-opacity duration-200 group-data-[collapsible=icon]:opacity-0";

export function WorkspaceLayout() {
  return (
    <TooltipProvider>
      <SidebarProvider><WorkspaceNavigation /></SidebarProvider>
    </TooltipProvider>
  );
}

function WorkspaceNavigation() {
  const pathname = useLocation({ select: (location) => location.pathname });
  const { setOpenMobile } = useSidebar();
  const session = useSession((state) => state.session);
  const setSession = useSession((state) => state.setSession);
  const setWorkspace = useSession((state) => state.selectWorkspace);
  const queryClient = useQueryClient();
  const navigate = useNavigate();
  const theme = useTheme();
  const token = session?.token ?? "";
  const email = session?.user.email ?? "";
  const [creating, setCreating] = useState(false);
  const workspaces = useQuery({
    queryKey: ["workspaces", token],
    queryFn: ({ signal }) => listWorkspaces(token, signal),
    enabled: Boolean(token),
    staleTime: 30_000,
    retry: false,
  });
  const active = workspaces.data?.items.find((workspace) => workspace.id === session?.workspaceId);
  const select = useMutation({
    mutationFn: (id: string) => selectWorkspace(token, id),
    onSuccess: async (result) => {
      setWorkspace(result.workspaceId);
      setCreating(false);
      await navigate({ to: "/reports" });
    },
  });
  const create = useMutation({
    mutationFn: (name: string) => createWorkspace(token, name),
    onSuccess: async (workspace) => {
      await queryClient.invalidateQueries({ queryKey: ["workspaces", token] });
      select.mutate(workspace.id);
    },
  });
  const signOut = useMutation({
    mutationFn: () => logout(token),
    onSettled: async () => {
      queryClient.clear();
      setSession(null);
      await navigate({ to: "/login", replace: true });
    },
  });

  function addWorkspace(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const name = String(new FormData(event.currentTarget).get("name")).trim();
    if (name) create.mutate(name);
  }

  return (
    <>
      <Sidebar variant="inset" collapsible="icon">
        <SidebarHeader>
          <SidebarMenu>
            <SidebarMenuItem>
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <SidebarMenuButton size="lg" tooltip="Switch workspace" aria-label="Switch workspace">
                    {/* The active workspace's icon, or the Zapp logo when it has none. It follows the workspace you switch to. */}
                    {/* Smaller than the 32px button, shown whole (object-contain, no rounded clip), and centred in the 32px button when the sidebar is collapsed, so an icon that fills its square is not cut at the edges. */}
                    <img src={active?.icon ?? "/logo.svg"} alt="" className="size-7 shrink-0 object-contain group-data-[collapsible=icon]:ml-1 group-data-[collapsible=icon]:size-6" />
                    <span className={`${label} min-w-0 flex-1 truncate`}>{active?.name ?? "Select workspace"}</span>
                    {IS_BETA ? <span className={`${label} rounded bg-muted px-1.5 py-0.5 text-[10px] font-medium uppercase`} title={VERSION}>Beta</span> : null}
                    <ChevronsUpDown className={label} />
                  </SidebarMenuButton>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="start" className="w-(--radix-dropdown-menu-trigger-width) min-w-56">
                  <DropdownMenuLabel>Workspaces</DropdownMenuLabel>
                  <DropdownMenuRadioGroup value={session?.workspaceId ?? ""} onValueChange={(id) => select.mutate(id)}>
                    {workspaces.data?.items.map((workspace) => (
                      <DropdownMenuRadioItem key={workspace.id} value={workspace.id}>
                        <span className="truncate">{workspace.name}</span>
                      </DropdownMenuRadioItem>
                    ))}
                  </DropdownMenuRadioGroup>
                  <DropdownMenuSeparator />
                  {session?.workspaceId && (
                    <DropdownMenuItem asChild>
                      <Link to="/workspace/settings" onClick={() => setOpenMobile(false)}><SlidersHorizontal />Workspace settings</Link>
                    </DropdownMenuItem>
                  )}
                  <DropdownMenuItem onSelect={() => setCreating(true)}><Plus />Create new workspace</DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            </SidebarMenuItem>
          </SidebarMenu>
        </SidebarHeader>
        <SidebarContent>
          <SidebarGroup>
            <SidebarMenu>
              <SidebarMenuItem>
                <SidebarMenuButton asChild isActive={pathname === "/reports"} tooltip="All Zapp">
                  <Link to="/reports" onClick={() => setOpenMobile(false)}><Video /><span className={label}>All Zapp</span></Link>
                </SidebarMenuButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarMenuButton asChild isActive={pathname === "/recording-links"} tooltip="Recording links">
                  <Link to="/recording-links" onClick={() => setOpenMobile(false)}><Link2 /><span className={label}>Recording links</span></Link>
                </SidebarMenuButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarMenuButton asChild isActive={pathname === "/folders"} tooltip="Folders">
                  <Link to="/folders" onClick={() => setOpenMobile(false)}><Folder /><span className={label}>Folders</span></Link>
                </SidebarMenuButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarMenuButton asChild isActive={pathname.startsWith("/reproduce")} tooltip="Reproduce">
                  <Link to="/reproduce" onClick={() => setOpenMobile(false)}><Repeat /><span className={label}>Reproduce</span></Link>
                </SidebarMenuButton>
              </SidebarMenuItem>
            </SidebarMenu>
          </SidebarGroup>
        </SidebarContent>
        <SidebarFooter>
          <SidebarMenu>
            <SidebarMenuItem>
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <SidebarMenuButton size="lg" tooltip={email} aria-label="Account menu">
                    <span className="grid size-8 shrink-0 place-items-center rounded-full bg-primary text-sm font-semibold uppercase text-primary-foreground">{email.charAt(0) || "?"}</span>
                    <span className={`${label} min-w-0 flex-1 truncate`}>{email}</span>
                    <ChevronsUpDown className={label} />
                  </SidebarMenuButton>
                </DropdownMenuTrigger>
                <DropdownMenuContent side="top" align="start" className="w-(--radix-dropdown-menu-trigger-width) min-w-56">
                  <DropdownMenuLabel className="truncate">{email}</DropdownMenuLabel>
                  <DropdownMenuSeparator />
                  <DropdownMenuSub>
                    <DropdownMenuSubTrigger><Moon />Switch theme</DropdownMenuSubTrigger>
                    <DropdownMenuSubContent>
                      <DropdownMenuRadioGroup value={theme} onValueChange={(value) => setTheme(value as Theme)}>
                        <DropdownMenuRadioItem value="light">Light</DropdownMenuRadioItem>
                        <DropdownMenuRadioItem value="dark">Dark</DropdownMenuRadioItem>
                        <DropdownMenuRadioItem value="system">System</DropdownMenuRadioItem>
                      </DropdownMenuRadioGroup>
                    </DropdownMenuSubContent>
                  </DropdownMenuSub>
                  <DropdownMenuItem asChild>
                    <Link to="/settings" onClick={() => setOpenMobile(false)}><Settings />Settings</Link>
                  </DropdownMenuItem>
                  <DropdownMenuSeparator />
                  <DropdownMenuItem disabled={signOut.isPending} onSelect={() => signOut.mutate()}><LogOut />Sign out</DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            </SidebarMenuItem>
          </SidebarMenu>
        </SidebarFooter>
      </Sidebar>
      <SidebarInset>
        <div className="relative flex min-h-0 min-w-0 flex-1 flex-col">
          <div className="absolute left-3 top-4 z-10 sm:left-4">
            <SidebarTrigger aria-label="Toggle navigation" />
          </div>
          <Outlet />
        </div>
      </SidebarInset>
      <Dialog open={creating} onOpenChange={setCreating}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>Create new workspace</DialogTitle>
            <DialogDescription>Workspaces keep reports and teammates together.</DialogDescription>
          </DialogHeader>
          {(create.error || select.error) && <Alert variant="destructive"><AlertDescription>{errorMessage(create.error ?? select.error)}</AlertDescription></Alert>}
          <form className="grid gap-3" onSubmit={addWorkspace}>
            <Field orientation="vertical">
              <FieldLabel htmlFor="new-workspace-name">Workspace name</FieldLabel>
              <Input id="new-workspace-name" name="name" maxLength={50} required autoFocus />
            </Field>
            <Button type="submit" disabled={create.isPending || select.isPending}><Plus />Create workspace</Button>
          </form>
        </DialogContent>
      </Dialog>
    </>
  );
}
