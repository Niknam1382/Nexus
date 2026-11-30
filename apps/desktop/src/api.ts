import type {
  CatalogResponse,
  ChatMessage,
  DownloadProgress,
  EngineResponse,
  Hardware,
  LoadBody,
  LocalModels,
  KvType,
  Pinning,
  Plan,
  SystemInfo,
} from "./types";

const BASE_KEY = "nexus.baseUrl";
const KEY_KEY = "nexus.apiKey";
const SESSION_KEY = "nexus.chatSession";

export const DEFAULT_BASE = "http://127.0.0.1:11435";

export function baseUrl(): string {
  const stored = localStorage.getItem(BASE_KEY)?.trim();
  return stored && stored.length > 0 ? stored.replace(/\/+$/, "") : DEFAULT_BASE;
}

export function setBaseUrl(url: string): void {
  localStorage.setItem(BASE_KEY, url.trim().replace(/\/+$/, ""));
}

export function apiKey(): string {
  return localStorage.getItem(KEY_KEY) ?? "";
}

export function setApiKey(key: string): void {
  localStorage.setItem(KEY_KEY, key);
}

/** Stable id for this chat so the Session Guard can replay it after a restart. */
export function chatSessionId(): string {
  let id = localStorage.getItem(SESSION_KEY);
  if (!id) {
    id = newSessionId();
    localStorage.setItem(SESSION_KEY, id);
  }
  return id;
}

export function newSessionId(): string {
  const random =
    typeof crypto !== "undefined" && "randomUUID" in crypto
      ? crypto.randomUUID()
      : Math.random().toString(36).slice(2);
  return `chat-${random}`;
}

export function rotateChatSession(): string {
  const id = newSessionId();
  localStorage.setItem(SESSION_KEY, id);
  return id;
}

export class NexusApiError extends Error {
  readonly status: number;
  readonly type: string;

  constructor(message: string, status: number, type: string) {
    super(message);
    this.name = "NexusApiError";
    this.status = status;
    this.type = type;
  }
}

function withAuth(extra: Record<string, string>): Record<string, string> {
  const key = apiKey();
  return key ? { ...extra, Authorization: `Bearer ${key}` } : extra;
}

function parseJson(text: string): unknown {
  try {
    return JSON.parse(text) as unknown;
  } catch {
    return null;
  }
}

async function json<T>(path: string, init: RequestInit = {}): Promise<T> {
  let res: Response;
  try {
    res = await fetch(baseUrl() + path, {
      ...init,
      headers: withAuth({
        "Content-Type": "application/json",
        ...((init.headers as Record<string, string> | undefined) ?? {}),
      }),
    });
  } catch {
    throw new NexusApiError(
      `Nexus backend is not reachable at ${baseUrl()}. Start it with \`nexus serve\`.`,
      0,
      "network_error",
    );
  }

  const text = await res.text();
  const body = text.length > 0 ? parseJson(text) : null;

  if (!res.ok) {
    const err = (body as { error?: { message?: string; type?: string } } | null)?.error;
    throw new NexusApiError(
      err?.message ?? `request failed with HTTP ${res.status}`,
      res.status,
      err?.type ?? "http_error",
    );
  }
  return (body ?? {}) as T;
}

export const api = {
  health: () => json<{ status: string }>("/health"),

  hardware: () => json<Hardware>("/v1/hardware"),

  system: () => json<SystemInfo>("/v1/system"),

  catalog: (ctx: number) => json<CatalogResponse>(`/v1/catalog?ctx=${ctx}`),

  plan: (body: {
    model_id: string;
    ctx: number;
    variant?: string;
    kv?: KvType;
    speculative?: boolean;
    pinning?: Pinning;
  }) => json<Plan>("/v1/plan", { method: "POST", body: JSON.stringify(body) }),

  engine: () => json<EngineResponse>("/v1/engine"),

  load: (body: LoadBody) =>
    json<{ status: string; plan: Record<string, unknown> }>("/v1/engine/load", {
      method: "POST",
      body: JSON.stringify(body),
    }),

  restart: () => json<{ status: string }>("/v1/engine/restart", { method: "POST" }),

  stop: () => json<{ status: string }>("/v1/engine/stop", { method: "POST" }),

  localModels: () => json<LocalModels>("/v1/models/local"),

  download: (model_id: string, quant?: string) =>
    json<{ status: string; key: string }>("/v1/models/download", {
      method: "POST",
      body: JSON.stringify(quant ? { model_id, quant } : { model_id }),
    }),

  downloads: () => json<{ downloads: DownloadProgress[] }>("/v1/models/downloads"),

  importPath: (path: string, model_id?: string) =>
    json<{ status: string; model: { model_id: string; quant: string } }>("/v1/models/import", {
      method: "POST",
      body: JSON.stringify(model_id ? { path, model_id } : { path }),
    }),

  saveConfig: (patch: Record<string, unknown>) =>
    json<Record<string, unknown>>("/v1/config", {
      method: "POST",
      body: JSON.stringify(patch),
    }),
};

export interface StreamHandlers {
  onDelta: (text: string) => void;
  onRestart: () => void;
}

/**
 * Stream a completion. Returns when the stream ends; throws on HTTP errors.
 * The SSE frames are the engine's own, so the deltas arrive exactly as
 * llama.cpp emitted them.
 */
export async function streamChat(
  sessionId: string,
  model: string,
  messages: ChatMessage[],
  signal: AbortSignal,
  handlers: StreamHandlers,
): Promise<void> {
  let res: Response;
  try {
    res = await fetch(`${baseUrl()}/v1/chat/completions`, {
      method: "POST",
      signal,
      headers: withAuth({
        "Content-Type": "application/json",
        Accept: "text/event-stream",
        "X-Nexus-Session": sessionId,
      }),
      body: JSON.stringify({ model, messages, stream: true, temperature: 0.7 }),
    });
  } catch (e) {
    if (signal.aborted) return;
    throw new NexusApiError(`engine request failed: ${String(e)}`, 0, "network_error");
  }

  if (!res.ok) {
    const text = await res.text();
    const err = (parseJson(text) as { error?: { message?: string; type?: string } } | null)?.error;
    throw new NexusApiError(
      err?.message ?? `request failed with HTTP ${res.status}`,
      res.status,
      err?.type ?? "http_error",
    );
  }
  if (res.headers.get("x-nexus-restart") === "true") {
    handlers.onRestart();
  }
  if (!res.body) {
    throw new NexusApiError("engine returned an empty stream", 0, "empty_stream");
  }

  const reader = res.body.getReader();
  const decoder = new TextDecoder();
  let carry = "";

  while (true) {
    const { done, value } = await reader.read();
    if (done) break;
    carry += decoder.decode(value, { stream: true });

    let idx = carry.indexOf("\n");
    while (idx >= 0) {
      const line = carry.slice(0, idx).trim();
      carry = carry.slice(idx + 1);
      idx = carry.indexOf("\n");

      if (!line.startsWith("data:")) continue;
      const data = line.slice(5).trim();
      if (data.length === 0 || data === "[DONE]") continue;

      const frame = parseJson(data) as
        | {
            choices?: { delta?: { content?: string } }[];
            nexus?: { error?: string; detail?: string };
          }
        | null;
      if (!frame) continue;

      if (frame.nexus?.error) {
        handlers.onRestart();
        continue;
      }
      const delta = frame.choices?.[0]?.delta?.content;
      if (typeof delta === "string" && delta.length > 0) {
        handlers.onDelta(delta);
      }
    }
  }
}
