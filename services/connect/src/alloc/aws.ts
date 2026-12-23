// AWS EC2 for Connect mixer nodes: the EC2 Query API (Version 2016-11-15), signed with SigV4 by
// aws4fetch. The Worker's IAM user may only describe instances, start/stop/terminate instances tagged
// corevideo-connect=node, and run instances from the one Connect launch template
// (infra/aws/iam-policy.json). RunInstances therefore sends only the template id, counts, an
// idempotency token, the bootstrap code as user data, and the tags: instance type, AMI, network and
// disk all come from the template.

import { AwsClient } from "aws4fetch";
import { CloudConfigError, CloudError, type Cloud, type Instance, type InstanceState } from "./cloud";

const VERSION = "2016-11-15";
const REGION = /^[a-z]{2}(-[a-z]+)+-[0-9]$/;
const INSTANCE_ID = /^i-[0-9a-z]{1,32}$/;
const LAUNCH_TEMPLATE = /^lt-[0-9a-f]{8,32}$/;
const NODE_ID = /^[a-z2-7]{16}$/;
const BOOTSTRAP_CODE = /^[a-z2-7]{26}$/;

export const TAG_KEY = "corevideo-connect";
export const TAG_VALUE = "node";
export const NODE_TAG_KEY = "corevideo-connect-node";

// ---- a small XML reader (EC2 responses: elements, text, the five predefined entities) ----

export type XmlNode = { name: string; text: string; children: XmlNode[] };

const ENTITIES: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'" };
const unescape = (s: string) =>
  s.replace(/&(amp|lt|gt|quot|apos|#\d+|#x[0-9a-fA-F]+);/g, (_, e: string) =>
    e[0] === "#" ? String.fromCodePoint(e[1] === "x" ? parseInt(e.slice(2), 16) : parseInt(e.slice(1), 10)) : ENTITIES[e]!,
  );

/** Parses an XML document into its root element. Throws on malformed input. */
export function parseXml(xml: string): XmlNode {
  const re = /<\?[^>]*\?>|<!--[\s\S]*?-->|<(\/?)([A-Za-z_][\w.:-]*)((?:\s+[^\s=/>]+\s*=\s*(?:"[^"]*"|'[^']*'))*)\s*(\/?)>|([^<]+)/g;
  const root: XmlNode = { name: "#root", text: "", children: [] };
  const stack: XmlNode[] = [root];
  let m: RegExpExecArray | null;
  let at = 0;
  while ((m = re.exec(xml))) {
    if (m.index !== at) throw new Error("malformed xml");
    at = re.lastIndex;
    const top = stack[stack.length - 1]!;
    if (m[5] !== undefined) {
      top.text += unescape(m[5]);
    } else if (m[2] !== undefined) {
      const name = m[2].includes(":") ? m[2].slice(m[2].indexOf(":") + 1) : m[2];
      if (m[1] === "/") {
        if (top.name !== name || stack.length === 1) throw new Error("malformed xml");
        top.text = top.children.length ? "" : top.text;
        stack.pop();
      } else {
        const el: XmlNode = { name, text: "", children: [] };
        top.children.push(el);
        if (m[4] !== "/") stack.push(el);
      }
    }
  }
  if (at !== xml.length || stack.length !== 1) throw new Error("malformed xml");
  const els = root.children;
  if (els.length !== 1) throw new Error("malformed xml");
  return els[0]!;
}

const child = (n: XmlNode | undefined, name: string) => n?.children.find((c) => c.name === name);
const kids = (n: XmlNode | undefined, name: string) => n?.children.filter((c) => c.name === name) ?? [];
const text = (n: XmlNode | undefined, name: string) => {
  const c = child(n, name);
  return c ? c.text.trim() : null;
};

function mapState(s: string | null): InstanceState {
  switch (s) {
    case "pending":
    case "running":
    case "stopping":
    case "stopped":
      return s;
    case "shutting-down":
    case "terminated":
      return "terminated";
    default:
      return "pending";
  }
}

function instanceOf(item: XmlNode): Instance {
  const id = text(item, "instanceId") ?? "";
  const state = mapState(text(child(item, "instanceState"), "name"));
  const ip = text(item, "ipAddress");
  let nodeId: string | null = null;
  for (const t of kids(child(item, "tagSet"), "item")) {
    if (text(t, "key") === NODE_TAG_KEY) nodeId = text(t, "value");
  }
  return { id, state, publicIp: state === "running" && ip ? ip : null, nodeId: nodeId && NODE_ID.test(nodeId) ? nodeId : null };
}

export type AwsConfig = {
  accessKeyId: string;
  secretAccessKey: string;
  region: string;
  launchTemplateId: string;
  fetch?: typeof fetch;
};

export class AwsCloud implements Cloud {
  private readonly client: AwsClient;
  private readonly endpoint: string;

  constructor(private readonly cfg: AwsConfig) {
    if (typeof cfg.accessKeyId !== "string" || cfg.accessKeyId.length < 16) throw new CloudConfigError("AWS_ACCESS_KEY_ID missing");
    if (typeof cfg.secretAccessKey !== "string" || cfg.secretAccessKey.length < 20) throw new CloudConfigError("AWS_SECRET_ACCESS_KEY missing");
    if (!REGION.test(cfg.region)) throw new CloudConfigError("AWS_REGION is not a region");
    if (!LAUNCH_TEMPLATE.test(cfg.launchTemplateId)) throw new CloudConfigError("AWS_LAUNCH_TEMPLATE_ID is not a launch template id");
    this.client = new AwsClient({ accessKeyId: cfg.accessKeyId, secretAccessKey: cfg.secretAccessKey, service: "ec2", region: cfg.region, retries: 0 });
    this.endpoint = `https://ec2.${cfg.region}.amazonaws.com/`;
  }

  private checkRegion(region: string): void {
    if (region !== this.cfg.region) throw new CloudConfigError(`no AWS configuration for region ${region}`);
  }

  private async call(action: string, params: Record<string, string>): Promise<XmlNode> {
    const body = new URLSearchParams({ Action: action, Version: VERSION, ...params }).toString();
    const signed = await this.client.sign(this.endpoint, {
      method: "POST",
      headers: { "content-type": "application/x-www-form-urlencoded; charset=utf-8" },
      body,
    });
    const res = await (this.cfg.fetch ?? fetch)(signed, { redirect: "manual", signal: AbortSignal.timeout(15_000) });
    const xml = await res.text();
    let doc: XmlNode | null = null;
    try {
      doc = parseXml(xml);
    } catch {
      doc = null;
    }
    if (!res.ok || !doc || doc.name === "Response") {
      const err = child(child(doc ?? undefined, "Errors"), "Error");
      const code = text(err, "Code") ?? `HTTP${res.status}`;
      throw new CloudError(/^[\w.]{1,64}$/.test(code) ? code : "Unknown", `${action} failed: ${code}`);
    }
    return doc;
  }

  private static id(id: string): string {
    if (!INSTANCE_ID.test(id)) throw new CloudConfigError("not an instance id");
    return id;
  }

  async list(region: string): Promise<Instance[]> {
    this.checkRegion(region);
    const out: Instance[] = [];
    let next: string | null = null;
    for (let page = 0; page < 50; page++) {
      const params: Record<string, string> = {
        "Filter.1.Name": `tag:${TAG_KEY}`,
        "Filter.1.Value.1": TAG_VALUE,
        MaxResults: "1000",
      };
      if (next) params.NextToken = next;
      const doc = await this.call("DescribeInstances", params);
      for (const r of kids(child(doc, "reservationSet"), "item")) {
        for (const i of kids(child(r, "instancesSet"), "item")) out.push(instanceOf(i));
      }
      next = text(doc, "nextToken");
      if (!next) return out;
    }
    throw new CloudError("TooManyPages");
  }

  async start(id: string): Promise<void> {
    await this.call("StartInstances", { "InstanceId.1": AwsCloud.id(id) });
  }

  async stop(id: string): Promise<void> {
    await this.call("StopInstances", { "InstanceId.1": AwsCloud.id(id) });
  }

  async terminate(id: string): Promise<void> {
    await this.call("TerminateInstances", { "InstanceId.1": AwsCloud.id(id) });
  }

  async launch(region: string, bootstrapCode: string, nodeId: string): Promise<Instance> {
    this.checkRegion(region);
    if (!BOOTSTRAP_CODE.test(bootstrapCode)) throw new CloudConfigError("user data must be a bootstrap code");
    if (!NODE_ID.test(nodeId)) throw new CloudConfigError("not a node id");
    const doc = await this.call("RunInstances", {
      "LaunchTemplate.LaunchTemplateId": this.cfg.launchTemplateId,
      MinCount: "1",
      MaxCount: "1",
      // Idempotency: a retried RunInstances for the same node returns the same instance.
      ClientToken: `connect-node-${nodeId}`,
      UserData: btoa(bootstrapCode),
      "TagSpecification.1.ResourceType": "instance",
      "TagSpecification.1.Tag.1.Key": TAG_KEY,
      "TagSpecification.1.Tag.1.Value": TAG_VALUE,
      "TagSpecification.1.Tag.2.Key": NODE_TAG_KEY,
      "TagSpecification.1.Tag.2.Value": nodeId,
    });
    const items = kids(child(doc, "instancesSet"), "item");
    if (items.length !== 1) throw new CloudError("UnexpectedResponse");
    const inst = instanceOf(items[0]!);
    if (!INSTANCE_ID.test(inst.id)) throw new CloudError("UnexpectedResponse");
    return { ...inst, nodeId };
  }
}
