// One 24 px grid, 2 px round stroke (Direction A icon set).
import type { ReactNode } from "react";

const Svg = ({ children, className = "ic" }: { children: ReactNode; className?: string }) => (
  <svg className={className} viewBox="0 0 24 24" aria-hidden="true" focusable="false" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
    {children}
  </svg>
);

export const Mark = () => (
  <svg className="mark" viewBox="0 0 28 28" aria-hidden="true" focusable="false">
    <rect x="1" y="1" width="26" height="26" rx="7" fill="none" stroke="currentColor" strokeWidth="2" />
    <rect x="7" y="13" width="3" height="8" rx="1.5" fill="currentColor" />
    <rect x="12.5" y="7" width="3" height="14" rx="1.5" fill="currentColor" />
    <rect x="18" y="10" width="3" height="11" rx="1.5" fill="currentColor" />
  </svg>
);

export const Ear = () => (
  <Svg>
    <path d="M4 15v-3a8 8 0 0 1 16 0v3" />
    <rect x="3" y="14" width="4.5" height="7" rx="1.5" />
    <rect x="16.5" y="14" width="4.5" height="7" rx="1.5" />
  </Svg>
);
export const EarOff = () => (
  <Svg>
    <path d="M4 15v-3a8 8 0 0 1 12.7-6.5M20 12v3" />
    <rect x="3" y="14" width="4.5" height="7" rx="1.5" />
    <rect x="16.5" y="14" width="4.5" height="7" rx="1.5" />
    <path d="M3 3l18 18" />
  </Svg>
);
export const Mic = () => (
  <Svg>
    <rect x="9" y="3" width="6" height="11" rx="3" />
    <path d="M5 11a7 7 0 0 0 14 0M12 18v3" />
  </Svg>
);
export const MicOff = () => (
  <Svg>
    <path d="M15 10V6a3 3 0 0 0-5.7-1.3M9 9v2a3 3 0 0 0 4.6 2.5M5 11a7 7 0 0 0 11.2 5.6M19 11a7 7 0 0 1-.6 2.8M12 18v3M3 3l18 18" />
  </Svg>
);
export const Phone = ({ ring = false }: { ring?: boolean }) => (
  <Svg className={ring ? "ic ring" : "ic"}>
    <path d="M5 4h4l2 5-2.5 1.5a11 11 0 0 0 5 5L15 13l5 2v4a2 2 0 0 1-2 2A16 16 0 0 1 3 6a2 2 0 0 1 2-2" />
  </Svg>
);
export const Hang = () => (
  <Svg>
    <path d="M3 14.5c5-4.7 13-4.7 18 0l-2.3 2.6-3.2-1.6.2-2.6a12 12 0 0 0-7.4 0l.2 2.6-3.2 1.6z" />
  </Svg>
);
export const Link = () => (
  <Svg>
    <path d="M2 9a14 14 0 0 1 20 0M5.5 12.5a9 9 0 0 1 13 0M9 16a4 4 0 0 1 6 0" />
    <circle cx="12" cy="19.5" r="1" fill="currentColor" />
  </Svg>
);
export const LinkOff = () => (
  <Svg>
    <path d="M2 9a14 14 0 0 1 6.5-3.5M22 9a14 14 0 0 0-8-3.9M5.5 12.5a9 9 0 0 1 4-2.3M18.5 12.5a9 9 0 0 0-2-1.4M9 16a4 4 0 0 1 6 0M3 3l18 18" />
  </Svg>
);
export const Leave = () => (
  <Svg>
    <path d="M14 4h4a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-4M10 16l-4-4 4-4M6 12h10" />
  </Svg>
);
export const Alert = () => (
  <Svg>
    <path d="M12 3l10 18H2z" />
    <path d="M12 10v5M12 18h0" />
  </Svg>
);
export const Reply = () => (
  <Svg>
    <path d="M9 7l-5 5 5 5M4 12h10a6 6 0 0 1 6 6v1" />
  </Svg>
);
/** All-talk: one source out to every channel. */
export const Broadcast = () => (
  <Svg>
    <circle cx="12" cy="12" r="2" />
    <path d="M8.5 15.5a5 5 0 0 1 0-7M15.5 8.5a5 5 0 0 1 0 7M5.6 18.4a9 9 0 0 1 0-12.8M18.4 5.6a9 9 0 0 1 0 12.8" />
  </Svg>
);
/** Program feed: a screen with a signal. */
export const Program = () => (
  <Svg>
    <rect x="3" y="5" width="18" height="12" rx="2" />
    <path d="M8 21h8M12 17v4" />
  </Svg>
);
/** Call signal: a flash. */
export const Flash = () => (
  <Svg>
    <path d="M13 3L5 14h6l-1 7 8-11h-6z" />
  </Svg>
);
