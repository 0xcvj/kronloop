export type Preset =
  | { kind: "daily"; hour: number; minute: number }
  | { kind: "weekly"; weekday: number; hour: number; minute: number }
  | { kind: "hourly"; minute: number }
  | { kind: "monthly"; day: number; hour: number; minute: number }
  | { kind: "yearly"; month: number; day: number; hour: number; minute: number }
  | { kind: "custom"; expr: string };

export function toCron(p: Preset): string {
  switch (p.kind) {
    case "daily":   return `${p.minute} ${p.hour} * * *`;
    case "weekly":  return `${p.minute} ${p.hour} * * ${p.weekday}`;
    case "hourly":  return `${p.minute} * * * *`;
    case "monthly": return `${p.minute} ${p.hour} ${p.day} * *`;
    case "yearly":  return `${p.minute} ${p.hour} ${p.day} ${p.month} *`;
    case "custom":  return p.expr;
  }
}

export function parseCron(expr: string): Preset {
  const parts = expr.trim().split(/\s+/);
  if (parts.length !== 5) return { kind: "custom", expr };
  const [min, hr, dom, mon, dow] = parts;
  const n = (s: string) => /^\d+$/.test(s) ? Number(s) : NaN;
  if (dom === "*" && mon === "*" && dow === "*" && !isNaN(n(min)) && !isNaN(n(hr)))
    return { kind: "daily", hour: n(hr), minute: n(min) };
  if (dom === "*" && mon === "*" && !isNaN(n(min)) && !isNaN(n(hr)) && !isNaN(n(dow)))
    return { kind: "weekly", weekday: n(dow), hour: n(hr), minute: n(min) };
  if (hr === "*" && dom === "*" && mon === "*" && dow === "*" && !isNaN(n(min)))
    return { kind: "hourly", minute: n(min) };
  if (!isNaN(n(dom)) && mon === "*" && dow === "*" && !isNaN(n(min)) && !isNaN(n(hr)))
    return { kind: "monthly", day: n(dom), hour: n(hr), minute: n(min) };
  if (!isNaN(n(dom)) && !isNaN(n(mon)) && dow === "*" && !isNaN(n(min)) && !isNaN(n(hr)))
    return { kind: "yearly", month: n(mon), day: n(dom), hour: n(hr), minute: n(min) };
  return { kind: "custom", expr };
}
