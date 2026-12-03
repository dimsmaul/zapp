import { useQueryClient } from "@tanstack/react-query";
import { Link, useSearch } from "@tanstack/react-router";
import { useEffect, useRef, useState } from "react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { errorMessage } from "@/lib/api";
import { exchangeSso } from "./api";
import { useSession } from "./session";

/** Where the SSO callback lands: trades its one-time code for a session, then goes where the sign-in started. */
export function SsoPage() {
  const { code, back } = useSearch({ from: "/login/sso" });
  const queryClient = useQueryClient();
  const setSession = useSession((state) => state.setSession);
  const [error, setError] = useState<unknown>(null);
  // The code works once; React's development double effect must not spend it twice.
  const started = useRef(false);

  useEffect(() => {
    if (started.current) return;
    started.current = true;
    if (!code) return setError(new Error("This sign-in link is incomplete. Sign in again."));
    exchangeSso(code).then((session) => {
      queryClient.clear();
      setSession(session);
      window.location.replace(back);
    }, setError);
  }, [code, back, queryClient, setSession]);

  return (
    <main className="grid min-h-svh place-items-center bg-sidebar p-6">
      <div className="grid w-full max-w-sm gap-4 text-center">
        {error ? (
          <>
            <Alert variant="destructive"><AlertDescription>{errorMessage(error)}</AlertDescription></Alert>
            <Button asChild variant="outline"><Link to="/login">Back to sign-in</Link></Button>
          </>
        ) : <p className="text-muted-foreground">Signing you in…</p>}
      </div>
    </main>
  );
}
