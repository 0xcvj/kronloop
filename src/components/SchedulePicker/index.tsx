import { useEffect, useState, useRef } from "react";
import { Label } from "@/components/ui/label";
import { Input } from "@/components/ui/input";
import { Tabs, TabsList, TabsTrigger, TabsContent } from "@/components/ui/tabs";
import { parseCron, toCron, type Preset } from "./presets";
import { SchedulePreview } from "./preview";

const WEEKDAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

export function SchedulePicker({
  value, onChange,
}: { value: string; onChange: (cron: string) => void }) {
  const [preset, setPreset] = useState<Preset>(() => parseCron(value));

  const onChangeRef = useRef(onChange);
  // Keep ref current so the sync effect below always calls the latest prop
  // without listing `onChange` as a dependency of that effect.
  useEffect(() => { onChangeRef.current = onChange; });

  useEffect(() => { onChangeRef.current(toCron(preset)); }, [preset]);

  return (
    <div className="space-y-3">
      <Tabs value={preset.kind} onValueChange={k => setPreset(defaultFor(k as Preset["kind"]))}>
        <TabsList>
          <TabsTrigger value="hourly">Hourly</TabsTrigger>
          <TabsTrigger value="daily">Daily</TabsTrigger>
          <TabsTrigger value="weekly">Weekly</TabsTrigger>
          <TabsTrigger value="monthly">Monthly</TabsTrigger>
          <TabsTrigger value="yearly">Yearly</TabsTrigger>
          <TabsTrigger value="custom">Custom</TabsTrigger>
        </TabsList>

        <TabsContent value="hourly">
          {preset.kind === "hourly" && (
            <div className="flex items-center gap-2">
              <Label>At minute</Label>
              <Input className="w-20" type="number" min={0} max={59}
                     value={preset.minute}
                     onChange={e => setPreset({ ...preset, minute: Math.max(0, Math.min(59, Number(e.target.value))) })} />
            </div>
          )}
        </TabsContent>

        <TabsContent value="daily">
          {preset.kind === "daily" && (
            <TimeInputs
              hour={preset.hour} minute={preset.minute}
              onHour={h => setPreset({ ...preset, hour: h })}
              onMinute={m => setPreset({ ...preset, minute: m })}
            />
          )}
        </TabsContent>

        <TabsContent value="weekly">
          {preset.kind === "weekly" && (
            <div className="space-y-3">
              <div className="flex gap-1">
                {WEEKDAYS.map((d, i) => (
                  <button key={d} type="button"
                          className={`px-3 py-1 rounded-md text-sm border ${preset.weekday === i ? "bg-primary text-primary-foreground" : ""}`}
                          onClick={() => setPreset({ ...preset, weekday: i })}>
                    {d}
                  </button>
                ))}
              </div>
              <TimeInputs hour={preset.hour} minute={preset.minute}
                          onHour={h => setPreset({ ...preset, hour: h })}
                          onMinute={m => setPreset({ ...preset, minute: m })} />
            </div>
          )}
        </TabsContent>

        <TabsContent value="monthly">
          {preset.kind === "monthly" && (
            <div className="space-y-3">
              <div className="flex items-center gap-2">
                <Label>On day</Label>
                <Input className="w-20" type="number" min={1} max={31}
                       value={preset.day}
                       onChange={e => setPreset({ ...preset, day: Math.max(1, Math.min(31, Number(e.target.value))) })} />
              </div>
              <TimeInputs hour={preset.hour} minute={preset.minute}
                          onHour={h => setPreset({ ...preset, hour: h })}
                          onMinute={m => setPreset({ ...preset, minute: m })} />
            </div>
          )}
        </TabsContent>

        <TabsContent value="yearly">
          {preset.kind === "yearly" && (
            <div className="space-y-3">
              <div className="flex items-center gap-2">
                <Label>In</Label>
                <select
                  className="h-9 rounded-md border border-input bg-transparent px-2 text-sm shadow-xs outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50"
                  value={preset.month}
                  onChange={e => setPreset({ ...preset, month: Number(e.target.value) })}
                >
                  {MONTHS.map((m, i) => (
                    <option key={m} value={i + 1}>{m}</option>
                  ))}
                </select>
                <Label>on day</Label>
                <Input className="w-20" type="number" min={1} max={31}
                       value={preset.day}
                       onChange={e => setPreset({ ...preset, day: Math.max(1, Math.min(31, Number(e.target.value))) })} />
              </div>
              <TimeInputs hour={preset.hour} minute={preset.minute}
                          onHour={h => setPreset({ ...preset, hour: h })}
                          onMinute={m => setPreset({ ...preset, minute: m })} />
            </div>
          )}
        </TabsContent>

        <TabsContent value="custom">
          {preset.kind === "custom" && (
            <Input className="font-mono" value={preset.expr}
                   onChange={e => setPreset({ ...preset, expr: e.target.value })} />
          )}
        </TabsContent>
      </Tabs>

      <SchedulePreview cron={toCron(preset)} />
    </div>
  );
}

function TimeInputs({ hour, minute, onHour, onMinute }: {
  hour: number; minute: number; onHour: (n: number) => void; onMinute: (n: number) => void;
}) {
  return (
    <div className="flex items-center gap-2">
      <Label>At</Label>
      <Input className="w-20" type="number" min={0} max={23} value={hour}
             onChange={e => onHour(Math.max(0, Math.min(23, Number(e.target.value))))} />
      <span>:</span>
      <Input className="w-20" type="number" min={0} max={59} value={minute}
             onChange={e => onMinute(Math.max(0, Math.min(59, Number(e.target.value))))} />
    </div>
  );
}

function defaultFor(kind: Preset["kind"]): Preset {
  switch (kind) {
    case "daily":   return { kind: "daily", hour: 9, minute: 0 };
    case "weekly":  return { kind: "weekly", weekday: 1, hour: 9, minute: 0 };
    case "hourly":  return { kind: "hourly", minute: 0 };
    case "monthly": return { kind: "monthly", day: 1, hour: 9, minute: 0 };
    case "yearly":  return { kind: "yearly", month: 1, day: 1, hour: 9, minute: 0 };
    case "custom":  return { kind: "custom", expr: "0 9 * * *" };
  }
}
