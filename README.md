<p align="center">
  <img src=".github/controllable-chaos.png" width="200" alt="Controllable Chaos, complier's mascot: a purple axolotl with mint gills and tail, smiling calmly">
</p>


<h1 align="center">complier</h1>

<p align="center"><b>Give your agents rules, not just instructions.</b></p>

A prompt asks an agent to publish only after a review. complier makes it so. You write which tool
calls count as which steps (a **translation unit**, in CEL) and the order those steps may happen in
(a **contract**, in CSP). Your agent's harness asks complier before it runs each MCP tool call,
and complier refuses the ones that are out of turn, telling the agent why.

Live demo and walkthrough: [complier.dev](https://www.complier.dev)

## How it works

```
  agent (Claude Code + the complier plugin)
    │  tool call, e.g. mcp__notion__notion-update-page {page_id: "p1", command: "replace_content"}
    ▼
  pre-tool-use hook ──── asks the daemon ────►  translation unit (CEL rules) ──►  event: overwritten.p1
    │                                                                               │
    │                                              is the event allowed by the contract (CSP) now?
    │                                                 no  ──►  denied before it runs, with the reason
    ▼  yes
  the harness runs the call on its own MCP server (e.g. Notion), with its own sign-in
```

- **Translation units are proven before they load.** Google's CEL verifier (with Z3) checks that no
  call matches two rules and every call matches a rule or the fallback. A unit that isn't proven
  is refused. See [`cel/README.md`](cel/README.md).
- **Contracts are CSP policies, proven and compiled by FDR.** A spec defines `Act`, `Value`,
  `Returns(x)` and a `Policy` over `attempt`, `allow`, `deny` and `result`, built from `Permit` and
  `Deny`, and it states its agent and system explicitly:

  ```csp
  Agent  = ControllableCHAOS
  System = prioritise(Agent [| {|attempt, allow, deny, result, refuse|} |] ComplierGuard(Policy),
                      <{|attempt|}, {refuse}>)
  ```

  With several agents, the spec declares `datatype Role`, every event carries the role
  (`attempt.writer.submit`), and each agent is its own `ControllableCHAOS`:
  `Agent = ||| r : Role @ ControllableCHAOS(r)`. An agent's calls are attempted as its
  `COMPLIER_ROLE`.

  At `machine up`, FDR checks that `Agent` is `ControllableCHAOS` (one per role) and `System` is that
  composition (so every property is proven against the most general agent), that the policy
  answers every attempt it takes, can't leave an agent waiting, is deterministic, with `finish`
  can't leave an agent unable to do anything unless it finished, and passes the
  spec's own assertions, then compiles it into an automaton. The daemon only walks that automaton;
  complier doesn't interpret CSP itself.
- **Allow, deny or refuse.** A call becomes `attempt.<role>.<action>`. If the policy offers it, the
  policy's own `allow` or `deny` edge is the verdict; if not, the call is refused and the policy
  stays where it was. Only allowed calls run.
- **Nothing polls the world.** Agents' translated calls are the only outside events.
- **Fails closed.** An MCP call the units don't cover, that can't be translated, or that can't be
  checked (no daemon, no machine) is denied. Built-in tools (Bash, Edit, ...) are checked only in
  a machine with a `claude-code` unit, which then blocks the ones it doesn't name; otherwise the
  hook only stops them editing the configuration that enforces all this.

## Repository map

| path | what it is | entry point |
| --- | --- | --- |
| [`website/`](website) | The Next.js site: landing page, the in-browser CEL + CSP playground, the CSP stepper, policy sequence diagrams, the research deck | `npm run dev` (from the root) |
| [`cli/`](cli) | The Rust `complier` CLI: daemon, Claude Code hooks, unit checker, MCP client for `gen` | `cargo build --manifest-path cli/Cargo.toml` |
| [`cel/`](cel) | CEL backend the CLI runs: cel-java 0.14.0 + verifier behind a small stdio bridge | `cel/build.sh` |
| [`plugin/`](plugin) | The plugin for Claude Code and Codex: complier's hooks (`hooks/hooks.json`, `hooks/codex.json`) and the workflow skill | `claude --plugin-dir plugin`; `codex plugin add complier@complier` |
| [`packages/`](packages) | Reviewed metadata for each MCP server (`complier gen` writes here) | `packages/notion/service.yaml` |
| [`examples/`](examples) | A translation unit for Notion, a small runnable demo machine and a saved-workflow example | `examples/units/notion.yaml`, `examples/demo/`, `examples/workflows/` |
| [`patterns/`](patterns) | The pattern library: multi-agent topologies (pipeline, dispatcher, fan-out, hierarchy, generator/critic, refinement, advisor, guard) as CSP processes, with a proven example of each | `patterns/patterns.csp`, `patterns/examples/` |
| [`fdr/`](fdr) | `complier-fdr`, which has FDR prove a policy and compile its automaton (bring your own FDR), and an earlier standalone guard demo | `fdr/build-complier-fdr.sh` |

## Quickstart

### Website

Needs Node.js 20.9+.

```sh
npm ci
npm run dev          # http://localhost:3000
npm run build        # production build (what Vercel runs)
npm run typecheck
npm test             # the stepper's and sequence diagrams' tests; set FDR_HOME to also compare traces with FDR's
```

The `/playground` runs entirely in the browser. The `/illustrations` page's live agent demos also need
`DEMO_PASSWORD` and `OPENAI_API_KEY` in the environment.

The `/stepper` runs plain CSP and shows the rule behind every transition. Besides prefix, `[]`,
`|~|`, `;`, guards and `[| {..} |]`, it has:

- `P ||| Q`: interleaving. Each event is one side's, and the other side keeps its state.
- `prioritise(P, <{a, b}, {r}>)`: FDR's priority operator. `r` happens only when `P` can do no
  `a` or `b`; τ and ✓ rank with the first class, and events in no class are never held back.
- `ControllableCHAOS({a, b}, {r})`: a builtin model of any agent, as in [`fdr/`](fdr):
  `(STOP |~| (|~| x:A @ x -> ControllableCHAOS(A, R))) [] ([] r:R @ r -> ControllableCHAOS(A, R))`.
  It may try any event of A or none, and always offers R. Its default example is the refusal
  guard: `prioritise(ControllableCHAOS(A, R) [| union(A, R) |] (Policy ||| RefusalLoop), <A, R>)`.

The `/sequence` page draws a policy (a spec as `complier machine up` loads it) as a sequence
diagram. The lifelines come from the spec's own `Agent` and `System`: the agent
(`Agent = ControllableCHAOS`, or `||| r : Role @ ControllableCHAOS(r)` for one lifeline per role)
and the monitor, `ComplierGuard(Policy)`. A spec without them, or with an agent or system complier
wouldn't admit, isn't drawn. Each allowed call is one bar on the monitor, with `attempt`
coming in, `allow` going out and the call's `result` coming in, all on its left. `[]` is drawn as an
external-choice fragment whose operands are offered together, and a result that decides where the
policy goes becomes a fragment over the call's values. Only happy paths are drawn: denials are
listed under the diagram and refusals are left out. Anything the diagram can't draw (`|~|`, `|||`,
replicated choice, events outside the prelude's channels) is an error that names it.

### CEL backend

Needs a JDK 11+ and curl. Downloads pinned jars (sha256-checked) and builds the bridge:

```sh
cel/build.sh         # ends with: cel/build.sh: wrote .../cel/build/backend.json
```

### CLI

Needs Rust (edition 2024), the CEL backend above and FDR. macOS or Linux.

**FDR is not included.** complier uses your own copy: download FDR 4 from
[cocotec.io/fdr](https://cocotec.io/fdr/) and run it once to get its licence. The licence is free
for academic work and personal research; other use needs a commercial licence from its makers (see
[their licensing terms](https://cocotec.io/fdr/licensing.html)). Then build the bridge to it:

```sh
fdr/build-complier-fdr.sh             # macOS: FDR from /Applications/FDR4.app; Linux: see fdr/README.md
```

```sh
cargo install --path cli --locked     # installs `complier` into ~/.cargo/bin
complier check examples/units/notion.yaml
# ... admitted: every pair of rules is disjoint and the rules with the fallback cover the domain
complier translate examples/units/notion.yaml notion-update-page '{"page_id": "p1", "command": "replace_content"}'
# notion-update-page -> overwritten.p1
```

Run the demo machine (the writer must draft, then recreate, in turn):

```sh
complier up                           # the daemon, in its own terminal
complier machine up demo --spec examples/demo/draft.csp --unit examples/demo/draft.yaml
complier machine act demo --role writer draft    # draft allowed; the policy is now at state 3
complier machine act demo --role writer draft    # Error: draft refused: the policy doesn't take draft from writer now
complier machine act demo --role writer other    # Error: other denied: the policy denied other
complier machine log demo
complier machine down demo
```

To put a real agent on it, give Claude Code the Notion MCP server under the name the unit's
service uses (`notion`), and start it with the plugin:

```sh
claude mcp add --transport http notion https://mcp.notion.com/mcp
COMPLIER_MACHINE=demo COMPLIER_ROLE=writer claude --plugin-dir plugin
```

`complier add` and `complier gen` are only needed to (re)generate a service's `tools.yaml`.

### Codex

complier's hooks run in Codex too (`complier hook --harness codex ...`, from `plugin/hooks/codex.json`),
against the same daemon, specs and proofs. Add the plugin to Codex once, then trust its hooks:

```sh
codex plugin marketplace add kavishsathia/complier     # or ~/.complier, or a checkout
codex plugin add complier@complier
codex                                                  # then /hooks: review complier's hooks and trust them
complier doctor                                        # ends its Codex line with: Codex runs complier's hooks
```

Codex skips hooks you haven't trusted, which would leave an agent unconstrained, so complier checks
with Codex (its app-server's `hooks/list`) before it relies on them: `complier agent` won't start a
Codex agent, and `complier workflow apply` won't bind a Codex session, until they are trusted.

`complier agent` starts an agent in a machine in either harness; it's what the demos and the workflow
launcher run:

```sh
complier agent --harness codex  --machine demo --role writer 'Draft the page.'
complier agent --harness claude --machine demo --role writer 'Draft the page.'   # claude --plugin-dir ~/.complier/plugin ...
```

What differs in Codex, and how complier handles it:

- **Built-in tools** are the service `codex` (`packages/codex`): shell commands are `Bash`, file edits are
  `apply_patch` (the patch in `command`). Each agent's built-in tools are checked by the unit for its own
  harness, so one machine can hold a `claude-code.yaml` and a `codex.yaml` and run agents of both; a
  machine whose units cover only the other harness's built-in tools blocks an agent's built-in tools.
- **MCP tool names**: Codex writes `-` and other characters as `_` (`mcp__notion__notion_fetch`); complier
  maps them back to the unit's tools, and refuses a name two tools share.
- **Exit status**: Codex's PostToolUse gives a shell command's output but not its exit status, so each
  Bash call complier allowed and translated runs with an exit trap that prints the status under a
  per-call nonce; complier reads it back (and removes the line). No status line counts as failed.
  The status is the command's own word, not Codex's: a command can read the trap and print a
  passing status line itself, so an agent that means to can make a failed command count as passed.
- **Failed calls**: Codex reports nothing for a call that errors (a patch that doesn't apply, a
  declined approval). Such a call stays in flight, so the agent's next call waits for it; when its turn
  ends, the Stop hook counts it as failed. The refusal tells the agent to end its turn if that call
  failed.
- **Denials** use `permissionDecision: "deny"`. Codex can't ask the user to confirm a command, so saving,
  applying or removing a workflow is refused there, with the exact command (and `--session`) for the user
  to run in their own terminal.

### Saved workflows in your own Claude Code

The plugin's `complier-workflows` skill has Claude notice when you ask for work that looks
repeatable (an order, or a gate such as "only commit once the tests pass") and ask whether to make it
a complier workflow. If you say yes, it drafts a spec and units, and `complier workflow save` proves
them (FDR and the CEL verifier) and keeps them in `~/.complier/workflows/<name>/` on your computer.
If you then also agree to apply it, `complier workflow apply` binds that Claude Code session to the
workflow, and the plugin's hooks check its tool calls from then on. The plugin's hook also has
Claude Code ask you to confirm each `save`, `apply` and `rm` command before it runs. New
sessions are told which workflows are saved, so Claude can offer one again when it fits.

Set it up once (the `workflow` command is new, so build complier from a checkout until a release
has it):

```sh
cel/build.sh && fdr/build-complier-fdr.sh   # the CEL backend, and the bridge to your licensed FDR
cargo install --path cli --locked           # puts `complier` in ~/.cargo/bin; Claude Code needs it on PATH
complier doctor                             # ends with: ready
```

Then, inside Claude Code, add the plugin and restart Claude Code so its hooks and skill load:

```
/plugin marketplace add kavishsathia/complier
/plugin install complier@complier
```

(`/plugin marketplace add /path/to/your/complier/checkout` installs from a checkout instead.)
`/plugin` then lists `complier` as enabled, and a request like "fix this, run the tests, then
commit" gets Claude offering to save it as a workflow.

```sh
complier workflow ls                        # saved workflows, and which are applied
complier workflow show test-before-commit    # its description, spec and units
complier workflow release test-before-commit  # stop an applied workflow (run it in your own terminal)
```

What an applied workflow enforces: every MCP tool call, and the built-in tools named by its
`claude-code` unit, are checked against its spec; other built-in tools and MCP tools no unit covers
are blocked; Claude can't release or edit the workflow itself; and until the policy finishes
(`SKIP`), Claude's Stop is turned back with what it may do next. When the policy finishes, the
session is let go. [`examples/workflows/test-before-commit`](examples/workflows/test-before-commit)
is a complete one: edits make the work untested, a passing test run makes it tested, and a commit is
allowed only while it's tested.

Tests: `cargo test --manifest-path cli/Cargo.toml` (they run the real CEL backend, so build it first).

## What works today

- Enforcement in Claude Code's and Codex's pre-tool-use hooks: every MCP call is translated and checked
  by the daemon before it runs, and fails closed.
- YAML translation units with CEL rules, proven disjoint and exhaustive at load time; calls outside
  the unit's domain, ambiguous calls and rule errors are refused.
- Policies in CSPm with the full language FDR accepts, proven and compiled by FDR at `machine up`;
  every call is allowed, denied or refused, and the agent gets the reason.
- The plugin's other hooks: session context, and holding an idle agent's Stop until it can act.
- Saved workflows (`complier workflow`), applied to one Claude Code or Codex session at a time, and the
  plugin's skill that offers them.
- Agents acting at the same time, one call in flight per role, and held calls: an attempt the
  policy answers only after other agents have acted, while the agent's call waits.
- The pattern library (`include "patterns.csp"`), with an example of each pattern whose guarantee
  FDR proves; [complier.dev/patterns](https://www.complier.dev/patterns) animates them.
- Only agents' actions (controllable events) for now: nothing observes the world.

## Licence

MIT, see [`LICENSE`](LICENSE). The website ships third-party builds of cel-java (Apache-2.0) and
Z3 (MIT) under `website/public/cel/`, with provenance and checksums in
[`website/app/_landing/cel/README.md`](website/app/_landing/cel/README.md); CheerpJ is loaded from
its CDN under its own licence. `cel/build.sh` downloads cel-java, Z3 and their dependencies from
Maven Central under their own licences.
