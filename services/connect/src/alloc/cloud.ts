// The cloud the capacity manager runs mixer nodes on. AwsCloud (aws.ts) in production; FakeCloud
// here for tests (settable boot delay, quota and failures). Every instance the Worker can touch is
// tagged corevideo-connect=node, and the IAM policy (infra/aws/iam-policy.json) refuses the rest.

export type InstanceState = "pending" | "running" | "stopping" | "stopped" | "terminated";

export type Instance = {
  id: string;
  state: InstanceState;
  publicIp: string | null;
  /** The node id tag (corevideo-connect-node) set at launch, or null. */
  nodeId: string | null;
};

export interface Cloud {
  /** Every Connect instance in `region` (tag corevideo-connect=node), any state but gone. */
  list(region: string): Promise<Instance[]>;
  start(id: string): Promise<void>;
  stop(id: string): Promise<void>;
  /**
   * Launches one instance from the Connect launch template. User data carries only `bootstrapCode`.
   * `nodeId` is the idempotency token and the corevideo-connect-node tag (reconcile after a crash).
   */
  launch(region: string, bootstrapCode: string, nodeId: string): Promise<Instance>;
  terminate(id: string): Promise<void>;
}

/** A refused or failed cloud call. `code` is the provider's error code (e.g. InsufficientInstanceCapacity). */
export class CloudError extends Error {
  constructor(
    readonly code: string,
    message = code,
  ) {
    super(message);
  }
}

/** Cloud configuration missing or invalid (credentials, launch template): nothing is attempted. */
export class CloudConfigError extends Error {}

type FakeInstance = {
  id: string;
  region: string;
  state: InstanceState;
  ip: string | null;
  nodeId: string;
  userData: string;
  /** When set, every start comes back on this address (an elastic IP); otherwise a new one. */
  elasticIp?: string;
  /** Clock second at which a pending instance is running. */
  readyAt: number;
};

/** In-memory cloud for tests. Time comes from `clock.now` (Unix seconds). */
export class FakeCloud implements Cloud {
  readonly instances = new Map<string, FakeInstance>();
  readonly calls: { op: "list" | "start" | "stop" | "launch" | "terminate"; id: string }[] = [];
  /** Seconds from launch/start until running. */
  bootDelayS = 60;
  /** Most non-terminated instances the account allows (InstanceLimitExceeded beyond). */
  quota = 1000;
  /** Error codes thrown by the next launch calls, one per call. */
  failLaunch: string[] = [];
  /** Error codes thrown by the next start calls. */
  failStart: string[] = [];
  /** Error codes thrown by the next stop calls. */
  failStop: string[] = [];
  private seq = 0;
  private ipSeq = 10;

  constructor(private readonly clock: { now: number }) {}

  private nextIp(): string {
    this.ipSeq += 1;
    return `203.0.113.${this.ipSeq}`;
  }

  private settle(i: FakeInstance): void {
    if (i.state === "pending" && this.clock.now >= i.readyAt) {
      i.state = "running";
      i.ip = i.elasticIp ?? this.nextIp();
    }
    if (i.state === "stopping") i.state = "stopped";
  }

  /** Adds an instance directly (test setup). */
  add(i: { id: string; region: string; state: InstanceState; ip: string | null; nodeId: string }): void {
    this.instances.set(i.id, { ...i, userData: "", readyAt: this.clock.now });
  }

  async list(region: string): Promise<Instance[]> {
    this.calls.push({ op: "list", id: region });
    const out: Instance[] = [];
    for (const i of this.instances.values()) {
      if (i.region !== region || i.state === "terminated") continue;
      this.settle(i);
      out.push({ id: i.id, state: i.state, publicIp: i.state === "running" ? i.ip : null, nodeId: i.nodeId });
    }
    return out;
  }

  private get(id: string): FakeInstance {
    const i = this.instances.get(id);
    if (!i || i.state === "terminated") throw new CloudError("InvalidInstanceID.NotFound");
    return i;
  }

  async start(id: string): Promise<void> {
    this.calls.push({ op: "start", id });
    const f = this.failStart.shift();
    if (f) throw new CloudError(f);
    const i = this.get(id);
    this.settle(i);
    if (i.state === "stopped") {
      i.state = "pending";
      i.ip = null;
      i.readyAt = this.clock.now + this.bootDelayS;
    }
  }

  async stop(id: string): Promise<void> {
    this.calls.push({ op: "stop", id });
    const f = this.failStop.shift();
    if (f) throw new CloudError(f);
    const i = this.get(id);
    if (i.state === "running" || i.state === "pending") {
      i.state = "stopping";
      i.ip = null;
    }
  }

  async launch(region: string, bootstrapCode: string, nodeId: string): Promise<Instance> {
    this.calls.push({ op: "launch", id: nodeId });
    const f = this.failLaunch.shift();
    if (f) throw new CloudError(f);
    // Idempotent on nodeId, as RunInstances is on its ClientToken.
    for (const i of this.instances.values()) {
      if (i.nodeId === nodeId) return { id: i.id, state: i.state, publicIp: i.ip, nodeId };
    }
    const live = [...this.instances.values()].filter((i) => i.state !== "terminated").length;
    if (live >= this.quota) throw new CloudError("InstanceLimitExceeded");
    this.seq += 1;
    const id = `i-${String(this.seq).padStart(17, "0")}`;
    this.instances.set(id, { id, region, state: "pending", ip: null, nodeId, userData: bootstrapCode, readyAt: this.clock.now + this.bootDelayS });
    return { id, state: "pending", publicIp: null, nodeId };
  }

  async terminate(id: string): Promise<void> {
    this.calls.push({ op: "terminate", id });
    const i = this.get(id);
    i.state = "terminated";
    i.ip = null;
  }

  /** Calls of one kind (test assertions). */
  ops(op: FakeCloud["calls"][number]["op"]): string[] {
    return this.calls.filter((c) => c.op === op).map((c) => c.id);
  }
}
