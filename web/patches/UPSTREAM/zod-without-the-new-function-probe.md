# zod without the `new Function` probe

Part of [Upstream twins of the patches](../UPSTREAM.md).

`zod@4.6.7.patch` (a dependency of `@assistant-ui/react-ag-ui`) and `zod@3.25.76.patch` (whose `zod/v4` is what
`@ag-ui/client` builds its schemas with) make zod's `allowsEval` answer `false` without
trying `new Function("")`. Zod 4 probes for eval once, when the first object schema is built. A content
security policy without `unsafe-eval` reports the caught throw as a `securitypolicyviolation`. The web's policy
must not have one (ADR 0054, decision 10: no `unsafe-eval`, and `e2e/csp.spec.ts` counts violations). Zod's own
escape is `z.config({ jitless: true })`, but it has to run before any schema is built. The schemas are built
when `@assistant-ui` is imported, from many files, so only a patch is early enough. The cost is
zod's JIT-compiled parsers, which the web's small payloads do not need. Delete the patch when a pinned
`@assistant-ui/react-ag-ui` sets `jitless` itself or zod stops probing. Not filed upstream.
