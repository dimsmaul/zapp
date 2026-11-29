import { useMutation } from "@tanstack/react-query";
import { ImagePlus } from "lucide-react";
import { type FormEvent, useRef } from "react";
import { AVATAR_COLORS, type AvatarColor, Avatar } from "@/components/avatar";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Field, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { updateProfile } from "@/features/auth/api";
import { useSession } from "@/features/auth/session";
import { errorMessage } from "@/lib/api";
import { iconDataUrl } from "@/lib/icon";

/** Name, photo, and the colour of your initials. Without a photo the app shows your initials on that colour. */
export function ProfileCard({ token }: { token: string }) {
  const session = useSession((state) => state.session);
  const setSession = useSession((state) => state.setSession);
  const user = session!.user;
  const fileInput = useRef<HTMLInputElement>(null);
  const save = useMutation({
    mutationFn: async (changes: { name?: string; color?: string; avatar?: File | "" }) =>
      updateProfile(token, { ...changes, avatar: changes.avatar instanceof File ? await iconDataUrl(changes.avatar) : changes.avatar }),
    onSuccess: (profile) => {
      const current = useSession.getState().session;
      if (current) setSession({ ...current, user: { ...current.user, ...profile } });
    },
  });

  function rename(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const name = String(new FormData(event.currentTarget).get("name")).trim();
    if (name !== (user.name ?? "")) save.mutate({ name });
  }

  return (
    <Card>
      <CardHeader><CardTitle>Profile</CardTitle><CardDescription>How you appear to the people you work with.</CardDescription></CardHeader>
      <CardContent className="grid gap-5">
        {save.isError && <Alert variant="destructive"><AlertDescription>{errorMessage(save.error)}</AlertDescription></Alert>}
        <div className="flex flex-wrap items-center gap-4">
          <Avatar person={user} className="size-16 text-xl" />
          <div className="flex flex-wrap gap-2">
            <input
              ref={fileInput} type="file" accept="image/*" className="hidden" aria-label="Choose a profile photo"
              onChange={(event) => {
                const file = event.target.files?.[0];
                event.target.value = "";
                if (file) save.mutate({ avatar: file });
              }}
            />
            <Button variant="outline" disabled={save.isPending} onClick={() => fileInput.current?.click()}><ImagePlus />{user.avatar ? "Change photo" : "Upload photo"}</Button>
            {user.avatar && <Button variant="ghost" disabled={save.isPending} onClick={() => save.mutate({ avatar: "" })}>Remove</Button>}
          </div>
        </div>
        {!user.avatar && (
          <div className="grid gap-2">
            <span className="text-sm font-medium">Colour</span>
            <div className="flex flex-wrap gap-2" role="radiogroup" aria-label="Colour of your initials">
              {(Object.keys(AVATAR_COLORS) as AvatarColor[]).map((color) => (
                <button
                  key={color} type="button" role="radio" aria-checked={user.color === color} aria-label={color}
                  disabled={save.isPending}
                  className={`size-8 rounded-full ${AVATAR_COLORS[color].split(" ")[0]} outline-offset-2 ${user.color === color ? "outline-2 outline-ring" : "hover:outline-2 hover:outline-ring/50"}`}
                  onClick={() => save.mutate({ color })}
                />
              ))}
            </div>
          </div>
        )}
        <form className="flex flex-wrap items-end gap-3" onSubmit={rename}>
          <Field orientation="vertical" className="min-w-56 max-w-sm flex-1">
            <FieldLabel htmlFor="profile-name">Name</FieldLabel>
            <Input id="profile-name" name="name" key={user.name ?? ""} defaultValue={user.name ?? ""} maxLength={80} placeholder="Your name" />
          </Field>
          <Button type="submit" disabled={save.isPending}>Save</Button>
        </form>
        <Field orientation="vertical" className="max-w-sm">
          <FieldLabel htmlFor="account-email">Email</FieldLabel>
          <Input id="account-email" value={user.email} readOnly />
        </Field>
      </CardContent>
    </Card>
  );
}
