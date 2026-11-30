import { useEffect, useRef, useState } from "react";
import type { ChatMessage, EngineResponse } from "../types";
import { apiKey, baseUrl, chatSessionId, rotateChatSession, setApiKey, streamChat } from "../api";
import { fmtCtx } from "../format";

function errorText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

export default function ChatPanel({ engine }: { engine: EngineResponse | null }) {
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [input, setInput] = useState("");
  const [streaming, setStreaming] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [key, setKey] = useState(() => apiKey());
  const [copied, setCopied] = useState(false);

  const controller = useRef<AbortController | null>(null);
  const session = useRef<string>(chatSessionId());
  const listRef = useRef<HTMLDivElement | null>(null);

  const status = engine?.engine;
  const ready = status?.state === "ready";

  useEffect(() => {
    const el = listRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [messages]);

  useEffect(() => {
    if (!copied) return;
    const id = setTimeout(() => setCopied(false), 1600);
    return () => clearTimeout(id);
  }, [copied]);

  const copyBase = async () => {
    try {
      await navigator.clipboard.writeText(`${baseUrl()}/v1`);
      setCopied(true);
    } catch {
      setError("Could not access the clipboard — copy the URL from the header instead.");
    }
  };

  const stop = () => {
    controller.current?.abort();
    controller.current = null;
    setStreaming(false);
  };

  const send = async () => {
    const text = input.trim();
    if (!text || streaming) return;
    if (!ready) {
      setError("Load a model first — the engine has to be ready before it can answer.");
      return;
    }

    setInput("");
    setError(null);
    setNotice(null);

    const history: ChatMessage[] = [...messages, { role: "user", content: text }];
    setMessages([...history, { role: "assistant", content: "" }]);

    const ac = new AbortController();
    controller.current = ac;
    setStreaming(true);

    try {
      await streamChat(session.current, status?.model_id ?? "nexus", history, ac.signal, {
        onDelta: (delta) =>
          setMessages((prev) => {
            const copy = prev.slice();
            const last = copy[copy.length - 1];
            if (last && last.role === "assistant") {
              copy[copy.length - 1] = { ...last, content: last.content + delta };
            }
            return copy;
          }),
        onRestart: () =>
          setNotice(
            "The engine restarted mid-stream. Your session was saved — send the message again and Nexus replays the conversation.",
          ),
      });
    } catch (e) {
      if (!ac.signal.aborted) {
        setError(errorText(e));
        // Drop a trailing empty assistant bubble so the transcript stays honest.
        setMessages((prev) => {
          const last = prev[prev.length - 1];
          return last?.role === "assistant" && last.content === "" ? prev.slice(0, -1) : prev;
        });
      }
    } finally {
      setStreaming(false);
      controller.current = null;
    }
  };

  const newChat = () => {
    stop();
    session.current = rotateChatSession();
    setMessages([]);
    setError(null);
    setNotice(null);
  };

  const saveKey = (value: string) => {
    setKey(value);
    setApiKey(value.trim());
  };

  return (
    <section className="panel chat">
      <header className="panel-head">
        <h2>Chat</h2>
        <div className="panel-head-actions">
          <span className="pill">
            {ready ? `${status?.model_id} @ ${fmtCtx(status?.ctx ?? 0)}` : "engine idle"}
          </span>
          <button type="button" className="ghost small" onClick={copyBase}>
            {copied ? "Copied" : "Copy API base URL"}
          </button>
          <button type="button" className="ghost small" onClick={newChat}>
            New chat
          </button>
        </div>
      </header>

      <div className="chat-key">
        <input
          type="password"
          value={key}
          placeholder="API key (only needed if you set one)"
          onChange={(e) => saveKey(e.target.value)}
          spellCheck={false}
        />
        <span className="hint">OpenAI-compatible: {baseUrl()}/v1</span>
      </div>

      <div className="messages" ref={listRef}>
        {messages.length === 0 ? (
          <div className="empty">
            {ready
              ? "Ask anything. The whole conversation is streamed from the local engine, and the session survives an engine restart."
              : "Load a model to start chatting."}
          </div>
        ) : null}
        {messages.map((m, i) => (
          <div key={i} className={`msg ${m.role}`}>
            <div className="msg-role">{m.role === "user" ? "you" : "nexus"}</div>
            <div className="msg-body">{m.content || (streaming && i === messages.length - 1 ? "…" : "")}</div>
          </div>
        ))}
      </div>

      {notice ? <div className="alert warn">{notice}</div> : null}
      {error ? <div className="alert bad">{error}</div> : null}

      <div className="composer">
        <textarea
          value={input}
          rows={3}
          placeholder={ready ? "Message the model…  (Enter to send, Shift+Enter for a new line)" : "Load a model first"}
          onChange={(e) => setInput(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              void send();
            }
          }}
          disabled={!ready}
        />
        {streaming ? (
          <button type="button" className="ghost" onClick={stop}>
            Stop
          </button>
        ) : (
          <button type="button" className="primary" onClick={() => void send()} disabled={!ready || input.trim() === ""}>
            Send
          </button>
        )}
      </div>

      <div className="chat-foot">
        <button
          type="button"
          className="link"
          onClick={async () => {
            try {
              const res = await fetch(`${baseUrl()}/v1/session/${session.current}`);
              if (!res.ok) {
                setError("No saved turn for this chat yet.");
                return;
              }
              setNotice("Session is saved on disk — it will be replayed if the engine dies.");
            } catch {
              setError("Cannot reach the backend.");
            }
          }}
        >
          Check session guard
        </button>
        <span className="hint mono">session {session.current.slice(0, 18)}…</span>
      </div>
    </section>
  );
}
