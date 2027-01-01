import type { SharedObject } from "@/lib/platform/types";
import { AddVariable, VariableActions } from "../components/agent-extras";
import { ENV_PREFIX, envField, envKeys } from "../lib/agent-form";
import { audienceWidening } from "../lib/audience";
import { platformDataProvider } from "../lib/data-provider";
import { placeHosted } from "../lib/hosted";
import type { Form, SharedKind } from "../lib/kinds";
import type { EditTarget } from "./edit-page";
import { undrawn } from "./form";

/** What a hosted tool server's page adds to its boxes: a control for each of its variables. */
const hosted = (kind: SharedKind): Partial<EditTarget> => ({
  fields: (draft) => [...(kind.edit?.fields ?? []), ...envKeys(draft).map(envField)],
  // a variable the person took out is not kept
  undrawn: (fields, form) => undrawn(fields, form).filter((key) => !key.startsWith(ENV_PREFIX)),
  extra: (field, draft, change) => <VariableActions field={field} draft={draft} change={change} />,
  after: (draft, change) => <AddVariable draft={draft} change={change} />,
  place: placeHosted,
});

/** The object's form as the page holds it. */
export const readShared = (kind: SharedKind, form: Form): Form => kind.edit?.read?.(form) ?? form;

/** The edit screen of one object of a shared kind, or of a new one. */
export function sharedTarget(kind: SharedKind, name?: string): EditTarget {
  const list = `/admin/${kind.slug}`;
  const view = (object: string) => `${list}?name=${encodeURIComponent(object)}`;
  return {
    resource: kind.slug,
    one: kind.one,
    name,
    fields: () => kind.edit?.fields ?? [],
    undrawn,
    send: (draft) => kind.edit?.write?.(draft) ?? draft,
    reread: async () => {
      const { data } = await platformDataProvider.getOne<SharedObject & { etag: string }>({
        resource: kind.slug,
        id: name as string,
      });
      const editable = data.managedBy === "dashboard" && !data.deleting;
      return editable && "form" in data.representation
        ? { form: readShared(kind, data.representation.form), etag: data.etag }
        : null;
    },
    back: name === undefined ? list : view(name),
    view,
    intro: kind.edit?.intro,
    // a new object is named by no agent yet
    more:
      name !== undefined && kind.edit?.fields.some((f) => f.key === "audience")
        ? audienceWidening
        : undefined,
    ...(kind.slug === "hosted-tool-servers" ? hosted(kind) : {}),
  };
}
