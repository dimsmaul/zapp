import { Download, Repeat } from "lucide-react";
import { EmptyState } from "@/components/empty-state";
import { Button } from "@/components/ui/button";
import { DESKTOP_DOWNLOAD_URL } from "@/lib/desktop";

/** Reproduce sends requests from your computer, which a browser page cannot do freely, so it lives in the desktop app. */
export function DesktopOnly() {
  return (
    <EmptyState
      icon={Repeat}
      title="Reproduce is available in Zapp Desktop"
      description="Replay the API calls behind an action against localhost or any other server. It needs the desktop app because a browser blocks these requests."
    >
      <Button asChild><a href={DESKTOP_DOWNLOAD_URL} target="_blank" rel="noreferrer"><Download />Download Zapp Desktop</a></Button>
    </EmptyState>
  );
}
