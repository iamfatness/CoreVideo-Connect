// Test-only stand-in for Manage (cvp-platform-core services/platform), auxiliary worker
// `corevideo-platform` in vitest.config.ts so Connect's PLATFORM_SSO binding (entrypoint PlatformSso)
// resolves in tests and the real binding path runs. ssoRedeem / ssoAccess / ssoRevoke record their
// arguments and answer what the test set with testSet({redeem, access, revoke}) (a value, or
// {throw: "message"} to throw: the platform unavailable); testCalls() returns the calls in order.
// No answer set: the method throws. State lives in this module, shared by every test file's calls.
import { WorkerEntrypoint } from "cloudflare:workers";

let answers = {};
let calls = [];

function answer(method, args) {
  calls.push({ method, args });
  const a = answers[method];
  if (a === undefined) throw new Error(`stub platform: no ${method} answer`);
  if (a && typeof a === "object" && "throw" in a) throw new Error(String(a.throw));
  return a;
}

export class PlatformSso extends WorkerEntrypoint {
  async ssoRedeem(a) {
    return answer("redeem", a);
  }
  async ssoAccess(a) {
    return answer("access", a);
  }
  async ssoRevoke(a) {
    return answer("revoke", a);
  }
  /** Test control: replaces every answer and clears the recorded calls. */
  async testSet(next) {
    answers = next ?? {};
    calls = [];
  }
  async testCalls() {
    return calls;
  }
}

export default {
  fetch() {
    return new Response("not found", { status: 404 });
  },
};
