export function KronbotAvatar({ name, color, size = 40 }: { name: string; color: string; size?: number }) {
  const initials = name.trim().split(/\s+/u).slice(0, 2).map(word => Array.from(word)[0] ?? "").join("").toUpperCase();
  return <span title={name} aria-label={name} className="inline-flex shrink-0 items-center justify-center rounded-full font-semibold" style={{ backgroundColor: color, color: "white", width: size, height: size, fontSize: size * 0.36 }}>{initials}</span>;
}
