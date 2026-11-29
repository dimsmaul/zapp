import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { type FormEvent, useRef, useState } from "react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { errorMessage } from "@/lib/api";
import type { ReportAccess } from "../reports/api";
import { createReproduction } from "./api";
import { buildSteps } from "./engine";

export type ReproduceTarget = { offsetMs: number; nextActionMs: number | null; label: string };

/** Names a reproduction, then saves the API calls the chosen action made. */
export function ReproduceDialog({ reportId, pageUrl, access, target, onClose }: {
  reportId: string;
  /** Where the recording was made; used to tell the app's backend from the web app itself. */
  pageUrl?: string;
  access: ReportAccess & { token: string };
  target: ReproduceTarget | null;
  onClose: () => void;
}) {
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const [name, setName] = useState("");
  const controller = useRef<AbortController>(null);
  const create = useMutation({
    mutationFn: async (title: string) => {
      controller.current = new AbortController();
      const steps = await buildSteps(reportId, access, target!.offsetMs, target!.nextActionMs, pageUrl, controller.current.signal);
      if (steps.length === 0) throw new Error("This action made no API calls (fetch or XHR) to reproduce.");
      return createReproduction(access.token, { name: title, reportId, action: target!.label, steps });
    },
    onSuccess: async (reproduction) => {
      await queryClient.invalidateQueries({ queryKey: ["reproductions"] });
      onClose();
      await navigate({ to: "/reproduce/$id", params: { id: reproduction.id } });
    },
  });

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const title = (name || target?.label || "").trim().slice(0, 80);
    if (title) create.mutate(title);
  }

  return (
    <Dialog open={target !== null} onOpenChange={(open) => { if (!open) { controller.current?.abort(); create.reset(); setName(""); onClose(); } }}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>Reproduce this action</DialogTitle>
          <DialogDescription>Saves the API calls this action made, so you can replay them against another server. Open them under Reproduce.</DialogDescription>
        </DialogHeader>
        {create.isError && <Alert variant="destructive"><AlertDescription>{errorMessage(create.error)}</AlertDescription></Alert>}
        <form className="grid gap-3" onSubmit={submit}>
          <Input aria-label="Reproduction name" maxLength={80} autoFocus placeholder={target?.label || "Name"} value={name} onChange={(event) => setName(event.target.value)} />
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose}>Cancel</Button>
            <Button type="submit" disabled={create.isPending}>{create.isPending ? "Collecting calls…" : "Create"}</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
