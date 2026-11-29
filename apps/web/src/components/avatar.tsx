/** The colours a person can pick for their initials. Spelled out in full so Tailwind keeps every class. */
export const AVATAR_COLORS = {
  slate: "bg-slate-600 text-white",
  red: "bg-red-600 text-white",
  orange: "bg-orange-600 text-white",
  amber: "bg-amber-600 text-white",
  green: "bg-green-600 text-white",
  teal: "bg-teal-600 text-white",
  blue: "bg-blue-600 text-white",
  violet: "bg-violet-600 text-white",
  pink: "bg-pink-600 text-white",
} as const;
export type AvatarColor = keyof typeof AVATAR_COLORS;

export type Person = { email: string; name?: string | null; avatar?: string | null; color?: string | null };

/** What someone is called: their name, or their email until they set one. */
export const displayName = (person: Person) => person.name?.trim() || person.email;

function initials(person: Person) {
  const words = person.name?.trim().split(/\s+/).filter(Boolean) ?? [];
  const letters = words.length > 1 ? words[0][0] + words[words.length - 1][0] : words[0]?.[0] ?? person.email[0] ?? "?";
  return letters.toUpperCase();
}

/** Their photo, or their initials on the colour they chose (the app's accent colour until they choose one). */
export function Avatar({ person, className = "size-8" }: { person: Person; className?: string }) {
  if (person.avatar) return <img src={person.avatar} alt="" className={`${className} shrink-0 rounded-full object-cover`} />;
  const color = AVATAR_COLORS[person.color as AvatarColor] ?? "bg-primary text-primary-foreground";
  return <span aria-hidden="true" className={`grid shrink-0 place-items-center rounded-full text-sm font-semibold ${color} ${className}`}>{initials(person)}</span>;
}
