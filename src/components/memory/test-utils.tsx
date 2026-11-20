import { render } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { Mock } from "vitest";
import type { Kronbot } from "@/types/relay";

/** Route mocked `invoke` calls by command name. A handler that throws rejects (the backend's refusal). */
export function routeInvoke(invoke: Mock, handlers: Record<string, (args: Record<string, unknown>) => unknown>) {
  invoke.mockImplementation((cmd: string, args: Record<string, unknown> = {}) => {
    const handler = handlers[cmd];
    if (!handler) return Promise.resolve(undefined);
    try { return Promise.resolve(handler(args)); } catch (error) { return Promise.reject(error); }
  });
}

export function refused(message: string) {
  return { kind: "validation", field: "x", message };
}

export function renderWithClient(ui: React.ReactNode) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return { client, ...render(<QueryClientProvider client={client}><MemoryRouter>{ui}</MemoryRouter></QueryClientProvider>) };
}

export function fakeBot(over: Partial<Kronbot> = {}): Kronbot {
  return {
    default_runtime: null, id: "bot1", name: "Scout", slug: "scout", role: "Research", instructions: "", working_style: "",
    avatar_color: "#333", default_model: null, default_tools: null, default_secret_keys: [], default_cwd: null,
    memory_enabled: true, memory_char_limit: 4000, memory_layout: 2, quarantined_at: null, quarantine_reason: null,
    deleted_at: null, created_at: 0, updated_at: 0, ...over,
  };
}

/** Make the next matchMedia lookups report reduced motion (or not). */
export function setReducedMotion(reduced: boolean) {
  window.matchMedia = ((query: string) => ({
    matches: reduced ? query.includes("reduce") && !query.includes("no-preference") : query.includes("no-preference"),
    media: query, onchange: null,
    addEventListener: () => {}, removeEventListener: () => {}, addListener: () => {}, removeListener: () => {},
    dispatchEvent: () => false,
  })) as unknown as typeof window.matchMedia;
}
