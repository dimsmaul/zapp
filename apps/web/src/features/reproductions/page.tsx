import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { Repeat, Trash2 } from "lucide-react";
import { EmptyState } from "@/components/empty-state";
import { Loading } from "@/components/skeletons";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";
import { useSession } from "@/features/auth/session";
import { errorMessage } from "@/lib/api";
import { isDesktop } from "@/lib/desktop";
import { deleteReproduction, listReproductions } from "./api";
import { DesktopOnly } from "./desktop-only";

export function ReproducePage() {
  const session = useSession((state) => state.session);
  const token = session?.token ?? "";
  const queryClient = useQueryClient();
  const queryKey = ["reproductions", token, session?.workspaceId] as const;
  const list = useQuery({ queryKey, queryFn: ({ signal }) => listReproductions(token, signal), enabled: Boolean(token && session?.workspaceId && isDesktop), retry: false });
  const remove = useMutation({ mutationFn: (id: string) => deleteReproduction(token, id), onSuccess: () => queryClient.invalidateQueries({ queryKey }) });
  const items = list.data?.items ?? [];
  const error = list.error ?? remove.error;

  return (
    <section className="w-full">
      <header className="flex min-h-16 flex-wrap items-center justify-between gap-3 border-b py-3 pl-14 pr-4 sm:pl-16 sm:pr-6">
        <h1 className="text-2xl font-semibold">Reproduce</h1>
      </header>
      <div className="grid gap-5 p-4 sm:p-6 lg:px-10 lg:py-8">
        {!isDesktop && <DesktopOnly />}
        {isDesktop && error && <Alert variant="destructive"><AlertDescription>{errorMessage(error)}</AlertDescription></Alert>}
        {isDesktop && list.isPending && <Loading label="Loading reproductions"><Skeleton className="h-40 rounded-xl" /></Loading>}
        {isDesktop && list.isSuccess && items.length === 0 && (
          <EmptyState icon={Repeat} title="No reproductions yet" description="Open a Zapp, go to Action, then double-click or right-click an action and choose Reproduce." />
        )}
        {items.length > 0 && (
          <Table>
            <TableHeader>
              <TableRow><TableHead>Name</TableHead><TableHead>Action</TableHead><TableHead className="w-24">API calls</TableHead><TableHead className="w-44">Created</TableHead><TableHead className="w-12"><span className="sr-only">Delete</span></TableHead></TableRow>
            </TableHeader>
            <TableBody>
              {items.map((item) => (
                <TableRow key={item.id}>
                  <TableCell className="font-medium"><Link to="/reproduce/$id" params={{ id: item.id }} className="hover:underline">{item.name}</Link></TableCell>
                  <TableCell className="max-w-64 truncate text-muted-foreground">{item.action || "—"}</TableCell>
                  <TableCell>{item.stepCount}</TableCell>
                  <TableCell className="text-muted-foreground">{new Date(item.createdAt).toLocaleString()}</TableCell>
                  <TableCell><Button variant="ghost" size="icon-sm" aria-label={`Delete ${item.name}`} disabled={remove.isPending} onClick={() => remove.mutate(item.id)}><Trash2 /></Button></TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        )}
      </div>
    </section>
  );
}
