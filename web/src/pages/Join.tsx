import { useEffect, useRef, useState, type CSSProperties, type FormEvent } from "react";
import type { Ear } from "../net/ear";
import { meter } from "../net/media";
import { EarPicker } from "../ui/EarPicker";
import { Mark } from "../ui/icons";

const mmss = (ms: number) => {
  const s = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
};

export type MicChoice = { stream: MediaStream; deviceId: string } | { why: "denied" | "absent" } | null;

type JoinProps = {
  name: string;
  onName: (v: string) => void;
  mic: MicChoice;
  inputs: MediaDeviceInfo[];
  onMic: (deviceId: string) => void;
  onAllowMic: () => void;
  outputs: MediaDeviceInfo[] | null;
  sinkId: string;
  onSink: (id: string) => void;
  ear: Ear;
  onEar: (e: Ear) => void;
  busy: string | null;
  status: string | null;
  nameError: boolean;
  onJoin: () => void;
};

export function JoinCard(p: JoinProps) {
  const meterRef = useRef<HTMLSpanElement>(null);
  const stream = p.mic && "stream" in p.mic ? p.mic.stream : null;
  useEffect(() => {
    if (!stream || !meterRef.current) return;
    return meter(stream, meterRef.current);
  }, [stream]);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!p.busy && p.name.trim()) p.onJoin();
  };
  return (
    <main className="gate">
      <form className="card" onSubmit={submit} aria-label="Join">
        <div className="brand">
          <Mark />
          <span>CoreVideo Connect</span>
        </div>
        <h1>Join</h1>
        <div className="field">
          <label htmlFor="nm">Name</label>
          <input
            id="nm"
            value={p.name}
            maxLength={40}
            required
            autoComplete="name"
            aria-invalid={p.nameError ? "true" : undefined}
            aria-describedby={p.nameError ? "nm-err" : undefined}
            onChange={(e) => p.onName(e.currentTarget.value)}
          />
          {p.nameError && (
            <p id="nm-err" className="field-error">
              Name not accepted
            </p>
          )}
        </div>
        <div className="field">
          <label htmlFor="mic">Mic</label>
          {stream ? (
            <div className="with-meter">
              <select id="mic" value={p.mic && "deviceId" in p.mic ? p.mic.deviceId : ""} onChange={(e) => p.onMic(e.currentTarget.value)}>
                {p.inputs.length === 0 && <option value="">Default</option>}
                {p.inputs.map((d, i) => (
                  <option key={d.deviceId} value={d.deviceId}>
                    {d.label || `Mic ${i + 1}`}
                  </option>
                ))}
              </select>
              <span className="meter" ref={meterRef} aria-hidden="true">
                <i />
              </span>
            </div>
          ) : (
            <div className="blocked" id="mic" role="status">
              <span>{p.mic === null ? "…" : "why" in p.mic && p.mic.why === "absent" ? "No mic" : "Mic blocked"}</span>
              {p.mic !== null && (
                <button className="btn" type="button" onClick={p.onAllowMic}>
                  Allow mic
                </button>
              )}
            </div>
          )}
        </div>
        {p.outputs && p.outputs.length > 0 && (
          <div className="field">
            <label htmlFor="out">Headphones</label>
            <select id="out" value={p.sinkId} onChange={(e) => p.onSink(e.currentTarget.value)}>
              <option value="">Default</option>
              {p.outputs.filter((d) => d.deviceId !== "default").map((d, i) => (
                <option key={d.deviceId} value={d.deviceId}>
                  {d.label || `Output ${i + 1}`}
                </option>
              ))}
            </select>
          </div>
        )}
        <EarPicker ear={p.ear} onEar={p.onEar} />
        {p.status && (
          <p className="field-error" role="alert">
            {p.status}
          </p>
        )}
        <button className="btn primary big" type="submit" disabled={p.busy !== null}>
          {p.busy ?? "Join"}
        </button>
        <a className="btn signin-link" href="/">
          Sign in
        </a>
      </form>
    </main>
  );
}

/** Node booting (Worker 202): elapsed time against the usual minute. */
export function StartingCard({ since }: { since: number }) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), 250);
    return () => clearInterval(id);
  }, []);
  const ms = now - since;
  return (
    <main className="gate">
      <div className="card" role="status" aria-label="Starting">
        <div className="brand">
          <Mark />
          <span>CoreVideo Connect</span>
        </div>
        <h1 className="big-state">Starting</h1>
        <div className="progress" style={{ "--p": Math.min(0.97, ms / 60_000).toFixed(3) } as CSSProperties}>
          <i />
        </div>
        <div className="meta">
          <span className="clock">{mmss(ms)}</span>
          <span className="me">~1:00</span>
        </div>
      </div>
    </main>
  );
}

/** A final state of the join: show full, link not valid, and so on. */
export function StateCard({ title, action, onAction }: { title: string; action?: string; onAction?: () => void }) {
  return (
    <main className="gate">
      <div className="card" role="status" aria-label={title}>
        <div className="brand">
          <Mark />
          <span>CoreVideo Connect</span>
        </div>
        <h1 className="big-state">{title}</h1>
        {action && onAction && (
          <button className="btn primary big" type="button" onClick={onAction}>
            {action}
          </button>
        )}
      </div>
    </main>
  );
}
