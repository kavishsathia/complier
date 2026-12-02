# ProB in complier

At `complier machine up` (and `verify`, and `workflow save`), [ProB](https://prob.hhu.de) proves a
spec's policy and compiles it into the automaton the daemon walks; complier never interprets CSP.
ProB is free (EPL) and isn't part of this repository: `prob/fetch.sh` downloads ProB 1.16.1 from its
makers into `prob/ProB`, and an installed release downloads it into `~/.complier/lib/ProB`.
`COMPLIER_PROB` points complier at another `probcli`.

```sh
prob/fetch.sh                                    # ends with: fetch.sh: ProB 1.16.1-final ... in .../prob/ProB
complier verify examples/two-agents/review-gate.csp
```

The code is [`cli/src/prob.rs`](../cli/src/prob.rs).

## The spec

A spec defines `Act` (its actions), `Value` and `Returns(x)` (what each action's calls return), and
`Policy`:

```csp
datatype Act = draft | recreate | other
datatype Value = done | failed
Returns(_) = {done, failed}

Policy   = Draft
Draft    = Permit(draft, \ _ @ Recreate) [] Deny(other, Draft)
Recreate = Permit(recreate, \ _ @ Draft) [] Deny(other, Recreate)
```

complier appends its prelude, which defines the channels, `Permit` and `Deny`, `ControllableCHAOS`,
and the agent and the system the policy runs in, `Agent` and `System`. A spec doesn't define those
(complier refuses one that does), but its own assertions can use them:

```csp
assert AfterAppend [T= System \ diff(Events, {|allow|})
```

With roles (`datatype Role`), every event carries the role that made it (`attempt.writer.submit`),
`Permit` and `Deny` take the role first, and the system has one agent per role. A spec with roles can
`include "patterns.csp"`, the [pattern library](../patterns), which complier has built in.

## What ProB checks

| check | assertion |
| --- | --- |
| every attempt the policy takes is answered with allow or deny, and every result it can return is accepted (one agent) | `ComplierHandshake [FD= Policy` |
| with roles, each role's attempts are answered before its next one, even if other agents act in between | `ComplierAnswers(r) [F= ComplierOnly(r)` |
| with roles, every result a role's allowed call can return is accepted until it comes back | `ComplierResults(r) [F= Policy` |
| no agent is left waiting for a verdict | `System :[deadlock free [F]]` |
| each verdict is determined | `Policy :[deterministic [FD]]` |
| the spec's own properties hold | every `assert` in the spec |

complier runs them all in one `probcli` call, and a failed check comes back with ProB's
counterexample, e.g. `after trace <attempt.appended, allow.appended, result.appended.done,
attempt.replaced> it refuses all of deny.replaced, allow.replaced, and must accept one`.

Then ProB explores `MAIN = Policy` and writes its state space (`-spdot`). complier removes τ and
determinises it; the policy being proven deterministic, the result is `normal(Policy)`. The daemon
answers a call by following `attempt.x` and then the policy's `allow.x` or `deny.x` edge, or refuses
it if the current state doesn't offer the attempt, which leaves the state where it was.

## The system, without `prioritise`

In the paper, the system is the most general agent against the guarded policy, with refusals only
when no attempt can happen:

```csp
prioritise(ControllableCHAOS [| {|attempt, allow, deny, result, refuse|} |] ComplierGuard(Policy),
           <{|attempt|}, {refuse}>)
```

ProB has no `prioritise`, and what complier checks doesn't need it. A refusal leaves the policy and
the agent where they were, so priority only removes refusal self-loops: with and without it, the
system has the same traces once refusals are hidden, and the same deadlocks.

The prelude's `System` also offers the agent's choices (which action, which result) externally
rather than internally. That keeps `ControllableCHAOS`'s traces, and, once the policy is
deterministic and accepts every result, its deadlocks: the system deadlocks only when every agent
waits for a verdict the policy doesn't give, whichever way the choices went. Without the internal
choices, ProB checks the three-worker fan-out example's deadlock freedom in half a second instead of
over a minute.

The spec's own assertions about `System` are trace properties, which both changes keep.

On every spec in this repository (the test fixtures, the examples and the pattern examples, 20 in
all), FDR agreed: the system with priority and `ControllableCHAOS`, and this one, have the same
deadlock verdict and the same traces with refusals hidden, and ProB's automaton accepts the same
traces as FDR's `normal(Policy)`.

## ProB's CSPm

ProB reads the CSPm FDR does, with a few differences that matter here: it has no `prioritise`,
`normal` or other compressions, `RUN` isn't built in (the prelude defines its own), and its
documentation says lambdas and currying are only partly tested. The pattern library's lambdas all
check.
