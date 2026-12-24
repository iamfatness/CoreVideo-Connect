// Signed-in pages (signed-in joins plan Task 6, docs/design/web-panel.md "Signed-in joins"): the
// sign-in card (also the failed sign-in, whose retry is the same two buttons) and Your shows.
import type { Me, MeShow } from "../net/me";
import { nextTime } from "../net/me";
import { Leave, Mark } from "../ui/icons";

/** Google / Microsoft, straight to that provider through Manage (plan decision 8). */
export function SignInCard({ failed = false }: { failed?: boolean }) {
  const title = failed ? "Sign-in failed" : "Sign in";
  return (
    <main className="gate">
      <section className="card" aria-labelledby="signin-title">
        <div className="brand">
          <Mark />
          <span>CoreVideo Connect</span>
        </div>
        <h1 id="signin-title" className={failed ? "failed" : undefined}>
          {title}
        </h1>
        <div className="providers">
          <a className="btn big provider" href="/auth/signin?provider=google">
            Google
          </a>
          <a className="btn big provider" href="/auth/signin?provider=microsoft">
            Microsoft
          </a>
        </div>
      </section>
    </main>
  );
}

type ShowsProps = {
  me: Me;
  /** The show a Join is in flight for (every Join is disabled meanwhile), or null. */
  joining: string | null;
  onJoin: (show: string) => void;
  onSignOut: () => void;
  /** A status line the person acts on ("Sign-out failed", "Server error"), or null. */
  status?: string | null;
  signingOut?: boolean;
};

function Row({ show, multiOrg, joining, onJoin }: { show: MeShow; multiOrg: boolean; joining: string | null; onJoin: (id: string) => void }) {
  const live = show.state === "live";
  const when = !live && show.starts_at !== null && show.state === "scheduled" ? nextTime(show.starts_at) : null;
  const busy = joining === show.id;
  return (
    <li className="showrow" data-show={show.id} data-state={show.state} data-joinable={show.joinable ? "yes" : "no"}>
      <div className="showid">
        <div className="showmeta">
          {live && <span className="livetag">Live</span>}
          {when && <time dateTime={new Date(show.starts_at! * 1000).toISOString()}>{when}</time>}
          {multiOrg && <span className="org" data-show-org>{show.org_name}</span>}
        </div>
        <h2 data-show-name>{show.name}</h2>
      </div>
      {show.joinable && (
        <button
          className={live ? "btn primary join large" : "btn join"}
          type="button"
          data-join={live ? "large" : "normal"}
          aria-label={`Join ${show.name}`}
          disabled={joining !== null}
          aria-busy={busy ? "true" : undefined}
          onClick={() => onJoin(show.id)}
        >
          {busy ? "Joining" : "Join"}
        </button>
      )}
    </li>
  );
}

/** Your shows: live first with the large Join; others with their next time. Order is the Worker's. */
export function ShowsPage({ me, joining, onJoin, onSignOut, status = null, signingOut = false }: ShowsProps) {
  return (
    <div className="app showsapp">
      <header className="top">
        <div className="brand">
          <Mark />
          <span className="show">CoreVideo Connect</span>
        </div>
        <span className="spacer" />
        <span className="person-name">{me.person.name}</span>
        <button className="leave signout" type="button" onClick={onSignOut} disabled={signingOut}>
          <Leave />
          <span>Sign out</span>
        </button>
      </header>
      <main className="shows">
        <h1>Your shows</h1>
        {status && (
          <p className="field-error" role="alert">
            {status}
          </p>
        )}
        {me.shows.length === 0 ? (
          <p className="noshows">No shows</p>
        ) : (
          <ul className="showlist">
            {me.shows.map((s) => (
              <Row key={s.id} show={s} multiOrg={me.multi_org} joining={joining} onJoin={onJoin} />
            ))}
          </ul>
        )}
      </main>
    </div>
  );
}
