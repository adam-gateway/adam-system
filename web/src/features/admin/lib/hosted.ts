import type { Form } from "./kinds";

/*
 * A hosted tool server as its page holds it. Its plain variables (`env`) and those from a Secret (`secretEnv`) are
 * one member each, as an A2A agent's are, so the same controls draw them; a range and its ports are one line.
 */

/** The page's own name of a variable: the same as in `agent-form.ts`, whose controls draw it. */
const PREFIX = "agent.env[";
const variable = (name: string) => `${PREFIX}${name}]`;
const nameOf = (key: string) => key.slice(PREFIX.length, -1);

const record = (v: unknown): Form =>
  typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Form) : {};
const items = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);

/** `203.0.113.0/24 443 8443` */
export const egressLines = (egress: unknown): string[] =>
  items(egress).map((range) => {
    const { cidr, ports } = record(range);
    return [cidr, ...items(ports)].join(" ");
  });

/** What is no port is sent as 0, which the API refuses on the line's own range. */
const rangeOf = (line: string) => {
  const [cidr = "", ...ports] = line.split(/[\s,]+/).filter(Boolean);
  return {
    cidr,
    ports: ports.map((p) => (/^\d{1,5}$/.test(p) && Number(p) < 65536 ? Number(p) : 0)),
  };
};

/** The API's form as the page's. A plain value may be a credential: it is held as read, and not shown. */
export function readHosted(form: Form): Form {
  const { env, secretEnv, egress, ...rest } = form;
  const plain = Object.entries(record(env)).map(([name, value]) => [
    variable(name),
    { keptValue: value },
  ]);
  const secret = items(secretEnv).map((v) => {
    const { name, secret: pick } = record(v);
    return [variable(String(name)), { secret: pick }];
  });
  return {
    ...rest,
    ...(items(egress).length ? { egress: egressLines(egress) } : {}),
    ...Object.fromEntries([...plain, ...secret]),
  };
}

/** The page's form as the API's. */
export function writeHosted(draft: Form): Form {
  const own = Object.entries(draft).filter(([key]) => !key.startsWith(PREFIX));
  const { egress, args, ...form } = Object.fromEntries(own);
  const env: Form = {};
  const secretEnv: Form[] = [];
  for (const [key, held] of Object.entries(draft)) {
    if (!key.startsWith(PREFIX)) continue;
    const { keptValue, value, secret } = record(held);
    if (secret !== undefined) secretEnv.push({ name: nameOf(key), secret });
    else env[nameOf(key)] = keptValue ?? value ?? "";
  }
  return {
    ...form,
    ...(items(args).length ? { args } : {}),
    ...(items(egress).length ? { egress: items(egress).map((l) => rangeOf(String(l))) } : {}),
    ...(Object.keys(env).length ? { env } : {}),
    ...(secretEnv.length ? { secretEnv } : {}),
  };
}

/** A refusal's field as the page names it, from what was sent. */
export function placeHosted(field: string, sent: Form): string {
  const secret = /^secretEnv\[(\d+)\]/.exec(field);
  if (secret) return variable(String(record(items(sent.secretEnv)[Number(secret[1])]).name));
  const plain = /^env\[(.+)\]$/.exec(field);
  return plain ? variable(plain[1] ?? "") : field;
}
