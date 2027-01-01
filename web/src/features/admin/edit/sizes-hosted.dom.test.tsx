// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { decode, encode } from "cborg";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { resetPlatformMe } from "@/lib/platform/access";
import { setRuntimeConfig } from "@/lib/runtime-config";
import { SHARED_MEMBERS } from "../../../../mock/platform-shared";
import { AdminArea } from "../components/admin-area";
import { NEEDS_PICK_LINE } from "../components/shared-detail";
import { SharedSection } from "../components/shared-section";

const address = vi.hoisted(() => ({ query: "", went: [] as string[] }));
vi.mock("next/navigation", () => ({
  useSearchParams: () => new URLSearchParams(address.query),
  useRouter: () => ({ replace: (href: string) => address.went.push(href) }),
}));

const READ = "platform:agents.read";
const HOSTED = "platform:hostedtoolservers.write";
const PICK = "platform:secrets.pick";
const ALL = [READ, HOSTED, PICK, "platform:resourceclasses.write", "platform:toolproviders.write"];
const IMAGE = `registry.example/tools/docs@sha256:${"a".repeat(64)}`;
const HOSTED_FORM = {
  name: "docs",
  image: IMAGE,
  port: 8080,
  args: ["--http"],
  env: { LOG_LEVEL: "s3cret-level" },
  secretEnv: [{ name: "API_KEY", secret: { secret: "search-key", key: "TOKEN" } }],
  resources: { limits: { memory: "256Mi" } },
  replicas: 1,
  egress: [{ cidr: "203.0.113.0/24", ports: [443, 8443] }],
};

let permissions: string[] = [];
let form: Record<string, unknown> = {};
let usedBy: string[] = [];
let sent: Record<string, unknown>[] = [];
let refusal: Record<string, unknown> | null = null;

const cbor = (value: unknown, status = 200) =>
  new Response(new Uint8Array(encode(value)), {
    status,
    headers: { "Content-Type": "application/cbor", ETag: '"1"' },
  });

async function answer(request: Request): Promise<Response> {
  const { pathname } = new URL(request.url);
  if (pathname === "/v1/me") return cbor({ permissions });
  if (pathname === "/v1/secret-keys") {
    return cbor({
      secretKeys: [{ externalSecret: "search-key", secret: "search-key", key: "TOKEN" }],
    });
  }
  const object = {
    name: form.name,
    title: null,
    managedBy: "dashboard",
    deleting: false,
    usedBy,
    usedByCount: usedBy.length,
    representation: { form },
  };
  if (request.method === "PUT") sent.push(decode(new Uint8Array(await request.arrayBuffer())));
  if (request.method !== "GET" && refusal) return cbor(refusal, refusal.status as number);
  const member = SHARED_MEMBERS[pathname.slice("/v1/".length)];
  return cbor(member ? { [member]: [object] } : object);
}

beforeEach(() => {
  permissions = ALL;
  form = HOSTED_FORM;
  usedBy = [];
  sent = [];
  refusal = null;
  address.went = [];
  setRuntimeConfig({ platformApiUrl: "https://app.test" });
  resetPlatformMe();
  vi.stubGlobal("fetch", answer);
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const open = (slug: string, query: string) => {
  address.query = query;
  return render(
    <AdminArea section={slug}>
      <SharedSection slug={slug} />
    </AdminArea>,
  );
};
const edit = async (slug: string, query = `name=${form.name}&edit`) => {
  const view = open(slug, query);
  await screen.findByRole("button", { name: "Save" });
  return view;
};
const type = (label: string, value: string) =>
  fireEvent.change(screen.getByLabelText(label), { target: { value } });
const press = (name: string) => fireEvent.click(screen.getByRole("button", { name }));
const save = async () => {
  press("Save");
  await waitFor(() => expect(sent).toHaveLength(1));
  return sent[0];
};

describe("a hosted tool server", () => {
  it("is sent back as it was read but for what changed", async () => {
    await edit("hosted-tool-servers");
    type("Replicas", "2");
    expect(await save()).toStrictEqual({ ...HOSTED_FORM, replicas: 2 });
  });

  it("never shows a plain variable's value or an argument, and takes a new one", async () => {
    const view = open("hosted-tool-servers", "name=docs");
    await screen.findByText("LOG_LEVEL");
    expect(view.baseElement.innerHTML).not.toContain("s3cret");
    expect(view.baseElement.innerHTML).not.toContain("--http");
    cleanup();
    const page = await edit("hosted-tool-servers");
    expect(page.baseElement.innerHTML).not.toContain("s3cret");
    press("Replace the value of LOG_LEVEL");
    type("Value of LOG_LEVEL", "debug");
    press("Remove API_KEY");
    type("New variable name", "MODE");
    press("Add variable");
    type("Value of MODE", "fast");
    const { secretEnv, ...rest } = HOSTED_FORM;
    expect(await save()).toStrictEqual({ ...rest, env: { LOG_LEVEL: "debug", MODE: "fast" } });
  });

  it("is made from its boxes, with a range and its ports on a line", async () => {
    await edit("hosted-tool-servers", "new");
    type("Name", "search");
    type("Image", IMAGE);
    type("Resource class", "medium");
    type("May connect to", "0.0.0.0/0 443, 80\n10.0.0.0/8 http\n");
    expect(await save()).toStrictEqual({
      name: "search",
      image: IMAGE,
      port: 8080,
      replicas: 1,
      resourceClass: "medium",
      egress: [
        { cidr: "0.0.0.0/0", ports: [443, 80] },
        { cidr: "10.0.0.0/8", ports: [0] },
      ],
    });
  });

  it("puts a refusal at the box it is about", async () => {
    refusal = {
      type: "urn:vymalo:agents:problem:validation",
      status: 422,
      errors: [
        { field: "secretEnv[0].secret", message: "is not offered" },
        { field: "egress[0].ports", message: "is 1 to 8 ports" },
      ],
    };
    await edit("hosted-tool-servers");
    press("Save");
    const offered = await screen.findByText(/is not offered/);
    expect(offered.closest("ul")?.id).toBe("edit-agent.env[API_KEY]-error");
    expect(screen.getByText(/is 1 to 8 ports/).closest("ul")?.id).toBe("edit-egress-error");
  });

  it("needs the right to pick when it names a Secret", async () => {
    permissions = [READ, HOSTED];
    open("hosted-tool-servers", "name=docs");
    expect(await screen.findByText(NEEDS_PICK_LINE)).toBeTruthy();
    expect(screen.queryByRole("link", { name: "Edit" })).toBeNull();
  });
});

describe("a resource class", () => {
  beforeEach(() => {
    form = { name: "medium", resources: { limits: { memory: "4Gi" } } };
  });

  it("is changed, and keeps its size member when emptied", async () => {
    await edit("resource-classes");
    type("Memory limit", "");
    type("Runtime class", "gvisor");
    expect(await save()).toStrictEqual({
      name: "medium",
      resources: {},
      runtimeClassName: "gvisor",
    });
  });

  it("links each object that uses it to its own page", async () => {
    usedBy = ["AgentEnvironment/pods", "HostedToolServer/docs", "Later/one", "chat"];
    open("resource-classes", "name=medium");
    const href = async (name: string) =>
      (await screen.findByRole("link", { name })).getAttribute("href");
    expect(await href("AgentEnvironment/pods")).toBe("/admin/environments?name=pods");
    expect(await href("HostedToolServer/docs")).toBe("/admin/hosted-tool-servers?name=docs");
    expect(await href("chat")).toBe("/admin/agent?name=chat");
    expect(screen.queryByRole("link", { name: "Later/one" })).toBeNull();
    expect(screen.getByText("Later/one")).toBeTruthy();
    cleanup();
    open("resource-classes", "");
    expect(await screen.findByText("4 objects")).toBeTruthy();
  });
});

describe("a tool server behind a hosted one", () => {
  it("names it in place of a URL, and back", async () => {
    form = { name: "docs", title: "Docs", url: "https://docs.example/mcp" };
    await edit("tool-servers");
    type("URL", "");
    fireEvent.change(screen.getAllByLabelText("Name")[0] as HTMLElement, {
      target: { value: "docs" },
    });
    expect(await save()).toStrictEqual({
      name: "docs",
      title: "Docs",
      hostedServer: { name: "docs" },
    });
    cleanup();
    sent = [];
    form = { name: "docs", title: "Docs", hostedServer: { name: "docs", path: "/mcp" } };
    await edit("tool-servers");
    fireEvent.change(screen.getAllByLabelText("Name")[0] as HTMLElement, { target: { value: "" } });
    type("URL", "https://docs.example/mcp");
    expect(await save()).toStrictEqual({
      name: "docs",
      title: "Docs",
      url: "https://docs.example/mcp",
    });
  });
});
