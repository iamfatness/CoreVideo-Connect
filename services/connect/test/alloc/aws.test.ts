import { env } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { AwsCloud, parseXml } from "../../src/alloc/aws";
import { CloudConfigError, CloudError } from "../../src/alloc/cloud";
import { CloudflareDns } from "../../src/alloc/dns";

const AKID = "AKIDEXAMPLE0000TEST";
const SECRET = "test-secret-key-not-a-secret-000000000000";
const LT = "lt-0123456789abcdef0";

type Captured = { req: Request; body: string };

function fakeEc2(responses: (string | { status: number; body: string })[]) {
  const seen: Captured[] = [];
  const f = async (input: RequestInfo | URL, init?: RequestInit) => {
    const req = new Request(input, init);
    seen.push({ req, body: await req.clone().text() });
    const r = responses.length > 1 ? responses.shift()! : responses[0]!;
    const { status, body } = typeof r === "string" ? { status: 200, body: r } : r;
    return new Response(body, { status, headers: { "content-type": "text/xml" } });
  };
  return { seen, fetch: f as typeof fetch };
}

const cloud = (f: typeof fetch) => new AwsCloud({ accessKeyId: AKID, secretAccessKey: SECRET, region: "us-east-1", launchTemplateId: LT, fetch: f });

const RUN_OK = `<?xml version="1.0" encoding="UTF-8"?>
<RunInstancesResponse xmlns="http://ec2.amazonaws.com/doc/2016-11-15/">
  <requestId>r-1</requestId><reservationId>r-0abc</reservationId>
  <instancesSet><item><instanceId>i-0123456789abcdef0</instanceId><imageId>ami-1</imageId>
    <instanceState><code>0</code><name>pending</name></instanceState>
    <tagSet><item><key>corevideo-connect</key><value>node</value></item><item><key>corevideo-connect-node</key><value>abcdefghijklmnop</value></item></tagSet>
  </item></instancesSet>
</RunInstancesResponse>`;

const hex = (b: ArrayBuffer) => [...new Uint8Array(b)].map((x) => x.toString(16).padStart(2, "0")).join("");
const enc = new TextEncoder();
const sha256 = async (s: string) => hex(await crypto.subtle.digest("SHA-256", enc.encode(s)));
async function hmac(key: ArrayBuffer | Uint8Array, data: string): Promise<ArrayBuffer> {
  const k = await crypto.subtle.importKey("raw", key, { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  return crypto.subtle.sign("HMAC", k, enc.encode(data));
}

/** An independent SigV4 check (AWS General Reference, "Signature Version 4 signing process"). */
async function expectedSignature(c: Captured): Promise<{ auth: string; signature: string }> {
  const auth = c.req.headers.get("authorization")!;
  const m = /^AWS4-HMAC-SHA256 Credential=([^/]+)\/(\d{8})\/([^/]+)\/([^/]+)\/aws4_request, SignedHeaders=([a-z0-9;-]+), Signature=([0-9a-f]{64})$/.exec(auth);
  if (!m) throw new Error(`not a SigV4 header: ${auth}`);
  const [, , date, region, service, signedHeaders] = m;
  const amzDate = c.req.headers.get("x-amz-date")!;
  const url = new URL(c.req.url);
  const names = signedHeaders!.split(";");
  const canonicalHeaders = names.map((n) => `${n}:${(n === "host" ? url.host : c.req.headers.get(n)!).trim()}\n`).join("");
  const canonical = [c.req.method, url.pathname, url.search.slice(1), canonicalHeaders, signedHeaders, await sha256(c.body)].join("\n");
  const scope = `${date}/${region}/${service}/aws4_request`;
  const toSign = ["AWS4-HMAC-SHA256", amzDate, scope, await sha256(canonical)].join("\n");
  let k = await hmac(enc.encode("AWS4" + SECRET), date!);
  k = await hmac(k, region!);
  k = await hmac(k, service!);
  k = await hmac(k, "aws4_request");
  return { auth, signature: hex(await hmac(k, toSign)) };
}

describe("aws", () => {
  it("run_instances_uses_launch_template_only_and_tags", async () => {
    const ec2 = fakeEc2([RUN_OK]);
    const inst = await cloud(ec2.fetch).launch("us-east-1", "abcdefghijklmnopqrstuvwxyz", "abcdefghijklmnop");
    expect(inst).toEqual({ id: "i-0123456789abcdef0", state: "pending", publicIp: null, nodeId: "abcdefghijklmnop" });
    expect(ec2.seen).toHaveLength(1);
    const { req, body } = ec2.seen[0]!;
    expect(req.method).toBe("POST");
    expect(req.url).toBe("https://ec2.us-east-1.amazonaws.com/");
    expect(req.headers.get("content-type")).toBe("application/x-www-form-urlencoded; charset=utf-8");
    // The whole signed query: the launch template decides instance type, AMI, network and disk.
    expect(Object.fromEntries(new URLSearchParams(body))).toEqual({
      Action: "RunInstances",
      Version: "2016-11-15",
      "LaunchTemplate.LaunchTemplateId": LT,
      MinCount: "1",
      MaxCount: "1",
      ClientToken: "connect-node-abcdefghijklmnop",
      UserData: btoa("abcdefghijklmnopqrstuvwxyz"),
      "TagSpecification.1.ResourceType": "instance",
      "TagSpecification.1.Tag.1.Key": "corevideo-connect",
      "TagSpecification.1.Tag.1.Value": "node",
      "TagSpecification.1.Tag.2.Key": "corevideo-connect-node",
      "TagSpecification.1.Tag.2.Value": "abcdefghijklmnop",
    });
    for (const forbidden of ["InstanceType", "ImageId", "SecurityGroup", "SecurityGroupId", "SubnetId", "KeyName", "IamInstanceProfile", "BlockDeviceMapping"]) {
      expect(body).not.toContain(forbidden);
    }
    // Only Connect bootstrap codes become user data; only node ids become tags.
    await expect(cloud(ec2.fetch).launch("us-east-1", "#!/bin/sh\nrm -rf /", "abcdefghijklmnop")).rejects.toBeInstanceOf(CloudConfigError);
    await expect(cloud(ec2.fetch).launch("us-east-1", "abcdefghijklmnopqrstuvwxyz", "bad id")).rejects.toBeInstanceOf(CloudConfigError);
    // One region per client: a different region is refused rather than signed for the wrong place.
    await expect(cloud(ec2.fetch).launch("eu-west-1", "abcdefghijklmnopqrstuvwxyz", "abcdefghijklmnop")).rejects.toBeInstanceOf(CloudConfigError);
    // An empty launch template id is a configuration error, never a template-less launch.
    expect(() => new AwsCloud({ accessKeyId: AKID, secretAccessKey: SECRET, region: "us-east-1", launchTemplateId: "" })).toThrow(CloudConfigError);
    expect(() => new AwsCloud({ accessKeyId: "", secretAccessKey: SECRET, region: "us-east-1", launchTemplateId: LT })).toThrow(CloudConfigError);
  });

  it("requests_signed_sigv4", async () => {
    const ec2 = fakeEc2([RUN_OK]);
    await cloud(ec2.fetch).launch("us-east-1", "abcdefghijklmnopqrstuvwxyz", "abcdefghijklmnop");
    const c = ec2.seen[0]!;
    const { auth, signature } = await expectedSignature(c);
    expect(auth).toContain(`Credential=${AKID}/`);
    expect(auth).toContain("/us-east-1/ec2/aws4_request");
    expect(auth.endsWith(`Signature=${signature}`)).toBe(true);
    expect(c.req.headers.get("x-amz-date")).toMatch(/^\d{8}T\d{6}Z$/);
    // The secret key never travels.
    expect(JSON.stringify([...c.req.headers]) + c.body).not.toContain(SECRET);
  });

  it("describe_start_stop_terminate_and_errors", async () => {
    const page1 = `<DescribeInstancesResponse><reservationSet><item><instancesSet>
      <item><instanceId>i-aaa</instanceId><instanceState><code>16</code><name>running</name></instanceState><ipAddress>203.0.113.5</ipAddress>
        <networkInterfaceSet><item><association><publicIp>9.9.9.9</publicIp></association><privateIpAddress>10.0.0.1</privateIpAddress></item></networkInterfaceSet>
        <tagSet><item><key>corevideo-connect-node</key><value>aaaaaaaaaaaaaaaa</value></item></tagSet></item>
      <item><instanceId>i-bbb</instanceId><instanceState><code>80</code><name>stopped</name></instanceState></item>
    </instancesSet></item></reservationSet><nextToken>tok2</nextToken></DescribeInstancesResponse>`;
    const page2 = `<DescribeInstancesResponse><reservationSet><item><instancesSet>
      <item><instanceId>i-ccc</instanceId><instanceState><name>shutting-down</name></instanceState></item>
    </instancesSet></item></reservationSet></DescribeInstancesResponse>`;
    const ok = `<StartInstancesResponse><requestId>x</requestId></StartInstancesResponse>`;
    const ec2 = fakeEc2([page1, page2, ok]);
    const c = cloud(ec2.fetch);
    expect(await c.list("us-east-1")).toEqual([
      { id: "i-aaa", state: "running", publicIp: "203.0.113.5", nodeId: "aaaaaaaaaaaaaaaa" },
      { id: "i-bbb", state: "stopped", publicIp: null, nodeId: null },
      { id: "i-ccc", state: "terminated", publicIp: null, nodeId: null },
    ]);
    const q1 = Object.fromEntries(new URLSearchParams(ec2.seen[0]!.body));
    expect(q1).toMatchObject({ Action: "DescribeInstances", "Filter.1.Name": "tag:corevideo-connect", "Filter.1.Value.1": "node" });
    expect(Object.fromEntries(new URLSearchParams(ec2.seen[1]!.body))).toMatchObject({ NextToken: "tok2" });
    await c.start("i-aaa");
    await c.stop("i-aaa");
    await c.terminate("i-aaa");
    expect(ec2.seen.slice(2).map((s) => Object.fromEntries(new URLSearchParams(s.body)))).toEqual([
      { Action: "StartInstances", Version: "2016-11-15", "InstanceId.1": "i-aaa" },
      { Action: "StopInstances", Version: "2016-11-15", "InstanceId.1": "i-aaa" },
      { Action: "TerminateInstances", Version: "2016-11-15", "InstanceId.1": "i-aaa" },
    ]);
    await expect(c.stop("i-bad id")).rejects.toBeInstanceOf(CloudConfigError);

    const err = fakeEc2([
      {
        status: 500,
        body: `<Response><Errors><Error><Code>InsufficientInstanceCapacity</Code><Message>We currently do not have sufficient capacity</Message></Error></Errors><RequestID>r</RequestID></Response>`,
      },
    ]);
    const e = await cloud(err.fetch)
      .launch("us-east-1", "abcdefghijklmnopqrstuvwxyz", "abcdefghijklmnop")
      .catch((x: unknown) => x);
    expect(e).toBeInstanceOf(CloudError);
    expect((e as CloudError).code).toBe("InsufficientInstanceCapacity");
    expect(parseXml("<a><b>1</b><b>2 &amp; 3</b></a>")).toEqual({ name: "a", text: "", children: [{ name: "b", text: "1", children: [] }, { name: "b", text: "2 & 3", children: [] }] });
  });

  it("iam_policy_allows_only_listed_actions", () => {
    type Cond = Record<string, Record<string, string | string[]>>;
    type Stmt = { Sid?: string; Effect: string; Action: string | string[]; Resource?: string | string[]; NotResource?: string; Condition?: Cond };
    const policy = JSON.parse(env.TEST_IAM_POLICY) as { Version: string; Statement: Stmt[] };
    expect(policy.Version).toBe("2012-10-17");
    const acts = (s: Stmt) => (Array.isArray(s.Action) ? s.Action : [s.Action]);
    for (const s of policy.Statement) {
      expect(s.Effect).toBe("Allow");
      for (const a of acts(s)) expect(a).not.toMatch(/\*/);
      const where = s.NotResource !== undefined ? "NotResource" : "Resource";
      expect(Object.keys(s).sort()).toEqual(["Action", "Effect", where, "Sid", ...(s.Condition ? ["Condition"] : [])].sort());
      // NotResource is only ever paired with conditions (an unconditional NotResource allow is near-"*").
      if (s.NotResource !== undefined) expect(s.Condition).toBeDefined();
    }
    const all = [...new Set(policy.Statement.flatMap(acts))].sort();
    expect(all).toEqual(["ec2:CreateTags", "ec2:DescribeInstances", "ec2:RunInstances", "ec2:StartInstances", "ec2:StopInstances", "ec2:TerminateInstances"]);
    const by = (a: string) => policy.Statement.filter((s) => acts(s).includes(a));

    const describe = by("ec2:DescribeInstances");
    expect(describe).toHaveLength(1);
    expect(acts(describe[0]!)).toEqual(["ec2:DescribeInstances"]);
    expect(describe[0]!.Resource).toBe("*");
    expect(describe[0]!.Condition).toBeUndefined();

    const lifecycle = by("ec2:StopInstances");
    expect(lifecycle).toHaveLength(1);
    expect(by("ec2:StartInstances")).toEqual(lifecycle);
    expect(by("ec2:TerminateInstances")).toEqual(lifecycle);
    expect(acts(lifecycle[0]!).sort()).toEqual(["ec2:StartInstances", "ec2:StopInstances", "ec2:TerminateInstances"]);
    expect(lifecycle[0]!.Resource).toMatch(/^arn:aws:ec2:[^:]+:[^:]+:instance\/\*$/);
    expect(lifecycle[0]!.Condition).toEqual({ StringEquals: { "aws:ResourceTag/corevideo-connect": "node" } });

    // RunInstances: every resource but the instance must come from the Connect template (no
    // overrides of AMI, subnet, security group, network interface, volume); the instance itself must
    // be launched from that template and be the Connect instance type.
    const run = by("ec2:RunInstances");
    expect(run).toHaveLength(2);
    for (const s of run) expect(acts(s)).toEqual(["ec2:RunInstances"]);
    const template = run.find((s) => s.NotResource !== undefined)!;
    const instance = run.find((s) => s.Resource !== undefined)!;
    expect(template).toBeDefined();
    expect(instance).toBeDefined();
    const lt = template.Condition!.ArnEquals!["ec2:LaunchTemplate"];
    expect(lt).toMatch(/^arn:aws:ec2:[^:]+:[^:]+:launch-template\/[^*]+$/);
    expect(template.NotResource).toMatch(/^arn:aws:ec2:[^:]+:[^:]+:instance\/\*$/);
    expect(template.Condition).toEqual({ ArnEquals: { "ec2:LaunchTemplate": lt }, Bool: { "ec2:IsLaunchTemplateResource": "true" } });
    expect(instance.Resource).toBe(template.NotResource);
    expect(instance.Condition).toEqual({ ArnEquals: { "ec2:LaunchTemplate": lt }, StringEquals: { "ec2:InstanceType": "c7i.large" } });

    const tags = by("ec2:CreateTags");
    expect(tags).toHaveLength(1);
    expect(acts(tags[0]!)).toEqual(["ec2:CreateTags"]);
    expect(tags[0]!.Resource).toMatch(/^arn:aws:ec2:[^:]+:[^:]+:instance\/\*$/);
    expect(tags[0]!.Condition).toEqual({ StringEquals: { "ec2:CreateAction": "RunInstances" } });
  });

  it("cloudflare_dns_writes_only_node_names_dns_only_ttl_60", async () => {
    const seen: { method: string; url: string; body: string | null; auth: string | null }[] = [];
    const f = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const req = new Request(input, init);
      seen.push({ method: req.method, url: req.url, body: req.method === "GET" ? null : await req.text(), auth: req.headers.get("authorization") });
      const result = req.method === "GET" && seen.length === 1 ? [] : req.method === "GET" ? [{ id: "rec1" }] : { id: "rec1" };
      return Response.json({ success: true, result });
    }) as typeof fetch;
    const zone = "0123456789abcdef0123456789abcdef";
    const dns = new CloudflareDns({ zoneId: zone, token: "dns-token-not-a-secret-000", domain: "connect.corevideo.io", fetch: f });
    await dns.setA("n-abcdefghijklmnop.connect.corevideo.io", "203.0.113.9");
    await dns.setA("n-abcdefghijklmnop.connect.corevideo.io", "203.0.113.10");
    expect(seen.map((s) => `${s.method} ${s.url.replace(`https://api.cloudflare.com/client/v4/zones/${zone}`, "")}`)).toEqual([
      "GET /dns_records?type=A&name=n-abcdefghijklmnop.connect.corevideo.io",
      "POST /dns_records",
      "GET /dns_records?type=A&name=n-abcdefghijklmnop.connect.corevideo.io",
      "PUT /dns_records/rec1",
    ]);
    expect(JSON.parse(seen[1]!.body!)).toEqual({ type: "A", name: "n-abcdefghijklmnop.connect.corevideo.io", content: "203.0.113.9", ttl: 60, proxied: false });
    expect(seen[0]!.auth).toBe("Bearer dns-token-not-a-secret-000");
    for (const name of ["connect.corevideo.io", "www.corevideo.io", "n-abcdefghijklmnop.evil.io", "x.n-abcdefghijklmnop.connect.corevideo.io"]) {
      await expect(dns.setA(name, "203.0.113.9")).rejects.toThrow();
    }
    await expect(dns.setA("n-abcdefghijklmnop.connect.corevideo.io", "::1")).rejects.toThrow();
  });
});
