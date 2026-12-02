// ProB proves a spec's policy and compiles it into the automaton a machine walks, so complier never
// interprets CSP itself. complier runs ProB's command line, probcli (EPL, free: prob/fetch.sh or
// install.sh downloads it from https://prob.hhu.de), on the spec with complier's prelude appended:
//
//   1. load: probcli evaluates `Act` (and `Role`, with roles); a spec that doesn't parse stops here.
//   2. admission: every check below, and every `assert` in the spec, in one probcli run. A failed
//      check comes back with ProB's counterexample.
//   3. compilation: probcli explores `MAIN = Policy` and writes its state space; complier removes τ
//      and determinises it (the policy is proven deterministic, so this is FDR's normal(Policy)).
//
// The spec doesn't write `Agent` or `System`: the prelude defines them. ProB has no `prioritise`,
// and none is needed for what is checked. A refusal leaves the policy and the agent where they were,
// so the system with and without priority reaches the same states: the same traces (refusals
// hidden) and the same deadlocks. The agent in `System` takes the choices ControllableCHAOS leaves
// open (which action, which result) externally: the same traces, and, the policy being deterministic
// and accepting every result, the same deadlocks, in a state space ProB explores in a fraction of the
// time.

use anyhow::{anyhow, bail, Context, Result};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

// The prelude every spec is loaded with: the paper's encoding, as CSPm ProB reads.
const PRELUDE: &str = r"
-- complier prelude, appended to the spec by complier.
channel attempt, allow, deny : Act
channel result : Act.Value
channel refuse
-- A call that is allowed runs, and its result is bound for the rest of the policy.
Permit(x, P) = attempt.x -> allow.x -> result.x?v : Returns(x) -> P(v)
Deny(x, P)   = attempt.x -> deny.x -> P
-- The most general agent: it may attempt any action, or nothing, and is always refusable. An
-- allowed call returns any value its action can return; neither the agent nor the policy picks it.
ControllableCHAOS = (STOP |~| (|~| x:Act @ attempt.x -> Await(x))) [] (refuse -> ControllableCHAOS)
Await(x) = allow.x -> (|~| v : Returns(x) @ result.x.v -> ControllableCHAOS) [] deny.x -> ControllableCHAOS
ComplierRun(A) = [] e : A @ e -> ComplierRun(A)
ComplierGuard(W) = W ||| ComplierRun({refuse})
-- The agent the system is checked with: ControllableCHAOS's traces, its choices offered externally.
Agent = (refuse -> Agent) [] ([] x : Act @ attempt.x -> (allow.x -> ([] v : Returns(x) @ result.x.v -> Agent) [] deny.x -> Agent))
System = Agent [| {|attempt, allow, deny, result, refuse|} |] ComplierGuard(Policy)
-- What a well-formed policy may do: take an attempt, answer exactly it, and if it allowed the call,
-- accept whatever the call returns.
ComplierHandshake = STOP |~| SKIP |~| (|~| x:Act @ attempt.x -> (deny.x -> ComplierHandshake |~| allow.x -> ([] v : Returns(x) @ result.x.v -> ComplierHandshake)))
MAIN = Policy
";

// The prelude for a spec that declares `datatype Role`: every event carries the role that made it.
const ROLE_PRELUDE: &str = r"
-- complier prelude (with roles), appended to the spec by complier.
channel attempt, allow, deny : Role.Act
channel result : Role.Act.Value
channel refuse : Role
-- A call that is allowed runs, and its result is bound for the rest of the policy.
Permit(r, x, P) = attempt.r.x -> allow.r.x -> result.r.x?v : Returns(x) -> P(v)
Deny(r, x, P)   = attempt.r.x -> deny.r.x -> P
-- The most general agent playing role r: it may attempt any action as r, or nothing, and is always
-- refusable. An allowed call returns any value its action can return.
ControllableCHAOS(r) = (STOP |~| (|~| x:Act @ attempt.r.x -> Await(r, x))) [] (refuse.r -> ControllableCHAOS(r))
Await(r, x) = allow.r.x -> (|~| v : Returns(x) @ result.r.x.v -> ControllableCHAOS(r)) [] deny.r.x -> ControllableCHAOS(r)
ComplierRun(A) = [] e : A @ e -> ComplierRun(A)
ComplierGuard(W) = W ||| ComplierRun({|refuse|})
-- The agents the system is checked with, one per role: ControllableCHAOS(r)'s traces, its choices
-- offered externally.
ComplierEager(r) = (refuse.r -> ComplierEager(r)) [] ([] x : Act @ attempt.r.x -> (allow.r.x -> ([] v : Returns(x) @ result.r.x.v -> ComplierEager(r)) [] deny.r.x -> ComplierEager(r)))
Agent = ||| r : Role @ ComplierEager(r)
System = Agent [| {|attempt, allow, deny, result, refuse|} |] ComplierGuard(Policy)
-- The same for one role's calls, with the other roles' events in between: the policy takes one
-- attempt from r, answers exactly it (perhaps only after other agents have acted: a held call), and
-- if it allowed the call, accepts whatever it returns, before r's next attempt. Seen from r alone,
-- the other roles' events hidden, it settles only where it answers r.
ComplierAnswers(r) = STOP |~| SKIP |~| (|~| x:Act @ attempt.r.x -> (deny.r.x -> ComplierAnswers(r) |~| allow.r.x -> ([] v : Returns(x) @ result.r.x.v -> ComplierAnswers(r))))
ComplierOnly(r) = Policy \ diff(Events, {|attempt.r, allow.r, deny.r, result.r|})
-- An allowed call's result comes back whenever the call finishes, whatever the other agents are
-- doing, so from the moment r's call is allowed the policy accepts every value it can return, in
-- every state, until one comes back.
ComplierChaos(A) = SKIP |~| STOP |~| (|~| e : A @ e -> ComplierChaos(A))
ComplierDue(r) = SKIP |~| STOP |~| (|~| x : Act @ allow.r.x -> ([] v : Returns(x) @ result.r.x.v -> ComplierDue(r)))
ComplierResults(r) = ComplierChaos(diff(Events, {|allow.r, result.r|})) ||| ComplierDue(r)
MAIN = Policy
";

// complier's pattern library, for a spec with roles that says `include "patterns.csp"`.
const PATTERNS: &str = include_str!("../../patterns/patterns.csp");

// The names the prelude defines, which a spec may not.
const RESERVED: &[&str] = &["Agent", "System", "MAIN", "Permit", "Deny", "ControllableCHAOS", "Await"];

// The most states the compiled policy may have.
const MAX_STATES: usize = 100_000;

#[derive(Clone, Debug)]
pub struct Check {
    pub what: String,
    pub assertion: String,
    pub passed: bool,
    pub detail: String,
}

// The compiled policy: Policy, τ removed and determinised. Each state's outgoing events, by name
// (`attempt.edit`, `allow.edit`, `deny.edit`, `result.edit.done`, `✓`); each leads to exactly one
// state.
#[derive(Clone, Debug)]
pub struct Automaton {
    pub root: usize,
    // A name for each state (the policy's process there, as ProB prints it), for logs.
    pub labels: Vec<String>,
    pub edges: Vec<BTreeMap<String, usize>>,
}

impl Automaton {
    #[cfg(test)]
    pub fn from_transitions(labels: Vec<String>, root: usize, transitions: &[(usize, &str, usize)]) -> Self {
        let mut edges = vec![BTreeMap::new(); labels.len()];
        for &(from, event, to) in transitions {
            edges[from].insert(event.to_string(), to);
        }
        Self { root, labels, edges }
    }
}

// What ProB said about a spec.
pub struct Report {
    pub prob: String,
    pub checks: Vec<Check>,
    pub problem: Option<String>,
    pub admitted: bool,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{}", self.prob)?;
        if let Some(p) = &self.problem {
            writeln!(f, "  error: {p}")?;
        }
        for c in &self.checks {
            write!(f, "  {} {} ({})", if c.passed { "✓" } else { "✗" }, c.what, c.assertion)?;
            if !c.passed && !c.detail.is_empty() {
                write!(f, ": {}", c.detail)?;
            }
            writeln!(f)?;
        }
        write!(f, "{}", if self.admitted { "admitted: ProB proved the policy and compiled it" } else { "NOT admitted" })
    }
}

pub struct Compiled {
    pub acts: Vec<String>,
    pub roles: Vec<String>,
    pub automaton: Automaton,
    pub report: Report,
}

// probcli: COMPLIER_PROB if set, else the one an installed release downloaded, else the one
// prob/fetch.sh downloaded into this checkout, PROB_HOME's, or probcli on PATH.
fn probcli() -> Result<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = std::env::var_os("COMPLIER_PROB") {
        candidates.push(PathBuf::from(path));
    }
    else if let Some(root) = crate::install::root() {
        candidates.push(root.join("lib/ProB/probcli"));
    }
    else {
        candidates.push(PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../prob/ProB/probcli")));
        if let Some(home) = std::env::var_os("PROB_HOME") {
            candidates.push(PathBuf::from(home).join("probcli"));
        }
        if let Some(path) = std::env::var_os("PATH") {
            candidates.extend(std::env::split_paths(&path).map(|dir| dir.join("probcli")));
        }
    }
    candidates.into_iter().find(|p| p.is_file()).ok_or_else(|| {
        anyhow!("complier can't find ProB. Run prob/fetch.sh in a checkout (or install.sh again), or point COMPLIER_PROB at probcli (https://prob.hhu.de)")
    })
}

fn run(probcli: &Path, file: &Path, args: &[String]) -> Result<String> {
    let out = Command::new(probcli)
        .arg(file)
        .args(args)
        .output()
        .with_context(|| format!("running {}", probcli.display()))?;
    Ok(format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

// ProB's own error lines, without its bookkeeping.
fn errors(out: &str) -> Option<String> {
    if !out.contains("! An error occurred") {
        return None;
    }
    let lines: Vec<&str> = out
        .lines()
        .filter_map(|l| l.strip_prefix("! "))
        .map(str::trim)
        .map(|l| match l.split_once("renameErrorMsg = \"") {
            // A name the spec uses and doesn't define: ProB prints the parser's Haskell value.
            Some((_, msg)) => msg.split('"').next().unwrap_or(l),
            None => l,
        })
        .filter(|l| {
            !l.is_empty()
                && !l.starts_with("An error occurred")
                && !l.starts_with("***")
                && !l.starts_with("Total Errors")
                && !l.starts_with("Std error")
                && l.contains(' ')
        })
        .collect();
    Some(if lines.is_empty() { "ProB couldn't load the spec".into() } else { lines.join("; ") })
}

// A set ProB printed, `{a,b}` -> [a, b].
fn members(out: &str, nth: usize) -> Vec<String> {
    let Some(text) = out.split("Evaluated Expression:").nth(nth + 1) else { return Vec::new() };
    let Some(inner) = text.trim_start().strip_prefix('{').and_then(|t| t.split('}').next()) else { return Vec::new() };
    inner.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

// ProB's counterexample, `[GO:,a,GO:,b,DEADLOCKS]`, in words: `trace <a, b> then deadlock`. After
// the trace (τ left out), ProB says why it fails: a deadlock; a refinement's process refusing every
// event the specification must accept there (CANNOT_REFUSE); or its last event being one the
// specification can't do (only the events after At_last_step_specification_can_do_one_of are).
fn counterexample(raw: &str) -> String {
    let inner = raw.trim().trim_start_matches('[').trim_end_matches(']');
    let tokens: Vec<&str> = inner.split(',').map(str::trim).filter(|t| !t.is_empty()).collect();
    let mut trace = Vec::new();
    let mut i = 0;
    while i + 1 < tokens.len() && tokens[i] == "GO:" {
        if tokens[i + 1] != "tau" {
            trace.push(tokens[i + 1]);
        }
        i += 2;
    }
    let mut sections: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut current = "";
    for &t in &tokens[i..] {
        if t.ends_with(':') || t == "DEADLOCKS" {
            current = t;
            sections.entry(t).or_default();
        } else {
            sections.entry(current).or_default().push(t);
        }
    }
    let show = |t: &[&str]| format!("<{}>", t.join(", "));
    let spec = sections.get("At_last_step_specification_can_do_one_of:").filter(|s| !s.is_empty());
    if sections.contains_key("DEADLOCKS") {
        format!("trace {} then deadlock", show(&trace))
    } else if sections.contains_key("CANNOT_REFUSE:") || sections.contains_key("CANNOT_REFUSE_COMPL:") {
        match spec {
            Some(spec) => format!("after trace {} it refuses all of {}, and must accept one", show(&trace), spec.join(", ")),
            None => format!("after trace {} it refuses events it must accept", show(&trace)),
        }
    } else if let (Some(spec), Some((last, before))) = (spec, trace.split_last()) {
        format!("trace {} then {last}, where only {} may happen", show(before), spec.join(", "))
    } else {
        format!("trace {}", show(&trace))
    }
}

// The result of each assertion, from the output of one probcli run that checked them in order.
// None if the output can't be matched to them (an assertion ProB couldn't parse prints nothing).
fn verdicts(out: &str, count: usize) -> Option<Vec<(bool, String)>> {
    let out = format!("\n{out}");
    let sections: Vec<&str> = out.split("\nCHECKING ").skip(1).collect();
    if sections.len() != count || out.contains("source: parsing_csp_declaration") {
        return None;
    }
    Some(
        sections
            .iter()
            .map(|s| {
                if s.contains("==> Model Check Successful") {
                    return (true, String::new());
                }
                let lines: Vec<&str> = s.lines().collect();
                let detail = lines
                    .iter()
                    .position(|l| l.contains("Counter-Example: ***") || l.contains("Counterexample: ***"))
                    .and_then(|i| lines.get(i + 1))
                    .map(|l| counterexample(l))
                    .unwrap_or_else(|| {
                        if s.contains("incomplete") { "ProB couldn't finish the check".into() } else { "failed".into() }
                    });
                (false, detail)
            })
            .collect(),
    )
}

// The state space ProB wrote (-spdot): the root MAIN starts at, each node's label, and every edge.
fn parse_dot(dot: &str) -> (Option<usize>, HashMap<usize, String>, Vec<(usize, String, usize)>) {
    let (mut root, mut labels, mut edges) = (None, HashMap::new(), Vec::new());
    let label = |line: &str| line.split("label=\"").nth(1).and_then(|l| l.rsplit_once('"')).map(|(l, _)| l.to_string());
    for line in dot.lines() {
        if let Some((from, rest)) = line.split_once(" -> ") {
            let Some(to) = rest.split_whitespace().next().and_then(|t| t.parse().ok()) else { continue };
            let Some(event) = label(rest) else { continue };
            if from == "root" {
                if event == "start_cspm_MAIN" {
                    root = Some(to);
                }
            } else if let Ok(from) = from.parse() {
                edges.push((from, event, to));
            }
        } else if let Some((node, _)) = line.split_once(" [shape=") {
            if let (Ok(node), Some(l)) = (node.parse(), label(line)) {
                labels.insert(node, l);
            }
        }
    }
    (root, labels, edges)
}

fn is_tau(event: &str) -> bool {
    event == "tau" || event.starts_with("tau(")
}

// τ removed and determinised (subset construction), from root.
fn determinise(
    root: usize,
    labels: &HashMap<usize, String>,
    edges: &[(usize, String, usize)],
) -> Result<Automaton> {
    let mut succ: HashMap<usize, Vec<(&str, usize)>> = HashMap::new();
    for (from, event, to) in edges {
        succ.entry(*from).or_default().push((event, *to));
    }
    let closure = |start: BTreeSet<usize>| {
        let mut out = start.clone();
        let mut stack: Vec<usize> = start.into_iter().collect();
        while let Some(n) = stack.pop() {
            for &(event, to) in succ.get(&n).map(Vec::as_slice).unwrap_or(&[]) {
                if is_tau(event) && out.insert(to) {
                    stack.push(to);
                }
            }
        }
        out
    };
    let start = closure(BTreeSet::from([root]));
    let mut index = HashMap::from([(start.clone(), 0)]);
    let mut order = vec![start];
    let mut out: Vec<BTreeMap<String, usize>> = Vec::new();
    let mut i = 0;
    while i < order.len() {
        let mut by_event: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
        for n in &order[i] {
            for &(event, to) in succ.get(n).map(Vec::as_slice).unwrap_or(&[]) {
                if !is_tau(event) {
                    let name = if event == "tick" { "✓".to_string() } else { event.to_string() };
                    by_event.entry(name).or_default().insert(to);
                }
            }
        }
        let mut row = BTreeMap::new();
        for (event, targets) in by_event {
            let protocol = ["attempt.", "allow.", "deny.", "result."].iter().any(|p| event.starts_with(p)) || event == "✓";
            if !protocol {
                bail!("the policy performs {event}; a policy may only use attempt, allow, deny and result (and terminate)");
            }
            let target = closure(targets);
            let to = match index.get(&target) {
                Some(&to) => to,
                None => {
                    if order.len() >= MAX_STATES {
                        bail!("the policy has more than {MAX_STATES} states");
                    }
                    index.insert(target.clone(), order.len());
                    order.push(target);
                    order.len() - 1
                }
            };
            row.insert(event, to);
        }
        out.push(row);
        i += 1;
    }
    let labels = order
        .iter()
        .map(|set| {
            let l = set.iter().next().and_then(|n| labels.get(n)).map(String::as_str).unwrap_or("");
            let l = l.strip_prefix("CSP: ").unwrap_or(l).replace("\\\\", "\\").replace("\\>", ">");
            if l.chars().count() > 80 { format!("{}…", l.chars().take(80).collect::<String>()) } else { l }
        })
        .collect();
    Ok(Automaton { root: 0, labels, edges: out })
}

// The spec with complier's prelude (and the pattern library, if it asks for it), or why it can't be.
fn assemble(source: &str) -> std::result::Result<(String, bool, Vec<String>), String> {
    let roles = source.lines().any(|l| {
        l.trim_start().strip_prefix("datatype").is_some_and(|r| {
            r.starts_with([' ', '\t']) && r.trim_start().strip_prefix("Role").is_some_and(|r| !r.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
        })
    });
    let mut text = String::new();
    let mut library = false;
    let mut asserts = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed == "include \"patterns.csp\"" {
            library = true;
            text.push('\n');
            continue;
        }
        let name: String = line.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        let defines = !name.is_empty() && line[name.len()..].trim_start().starts_with(['=', '(']);
        if defines && (RESERVED.contains(&name.as_str()) || name.starts_with("Complier")) {
            return Err(if name == "Agent" || name == "System" {
                format!("the spec defines {name}, which complier now defines itself (the agent, and the system it runs in): delete the spec's Agent and System")
            } else {
                format!("the spec defines {name}, a name complier's prelude uses")
            });
        }
        if let Some(a) = trimmed.strip_prefix("assert ") {
            asserts.push(a.trim().to_string());
            text.push('\n');
            continue;
        }
        text.push_str(line);
        text.push('\n');
    }
    if library && !roles {
        return Err("the pattern library (include \"patterns.csp\") is for specs with roles: declare datatype Role".into());
    }
    text.push_str(if roles { ROLE_PRELUDE } else { PRELUDE });
    if library {
        text.push_str(PATTERNS);
    }
    Ok((text, roles, asserts))
}

// Has ProB prove and compile the spec. Ok(Err(report)) when ProB ran but didn't admit it; Err when
// ProB couldn't run at all.
pub fn compile(spec: &Path) -> Result<std::result::Result<Compiled, Report>> {
    let probcli = probcli()?;
    let source = std::fs::read_to_string(spec).with_context(|| format!("reading {}", spec.display()))?;
    let mut report = Report { prob: "ProB".into(), checks: Vec::new(), problem: None, admitted: false };
    let (text, roles, asserts) = match assemble(&source) {
        Ok(a) => a,
        Err(problem) => {
            report.problem = Some(format!("load: {problem}"));
            return Ok(Err(report));
        }
    };
    let dir = std::env::temp_dir().join(format!("complier-prob-{}-{}", std::process::id(), unique()));
    std::fs::create_dir_all(&dir)?;
    let result = prove(&probcli, &dir, &text, roles, &asserts, report);
    let _ = std::fs::remove_dir_all(&dir);
    result
}

fn prove(
    probcli: &Path,
    dir: &Path,
    text: &str,
    roles: bool,
    asserts: &[String],
    mut report: Report,
) -> Result<std::result::Result<Compiled, Report>> {
    let file = dir.join("spec.csp");
    std::fs::write(&file, text)?;

    // 1. load
    let mut eval = vec!["-version".to_string(), "-csp_eval".to_string(), "Act".to_string()];
    if roles {
        eval.extend(["-csp_eval".to_string(), "Role".to_string()]);
    }
    let out = run(probcli, &file, &eval)?;
    report.prob = version(&out).ok_or_else(|| anyhow!("{} isn't ProB's probcli", probcli.display()))?;
    if let Some(problem) = errors(&out) {
        report.problem = Some(format!("load: {problem}"));
        return Ok(Err(report));
    }
    let acts = members(&out, 0);
    let role_names = if roles { members(&out, 1) } else { Vec::new() };
    if acts.is_empty() {
        report.problem = Some("load: Act must have at least one value".into());
        return Ok(Err(report));
    }
    if roles && role_names.is_empty() {
        report.problem = Some("load: Role must have at least one value".into());
        return Ok(Err(report));
    }

    // 2. admission
    let mut checks: Vec<(String, String)> = Vec::new();
    if !roles {
        checks.push((
            "every attempt the policy takes is answered with allow or deny, and every result an allowed call can return is accepted".into(),
            "ComplierHandshake [FD= Policy".into(),
        ));
    }
    for r in &role_names {
        checks.push((
            format!("every attempt the policy takes from {r} is answered with allow or deny before {r}'s next attempt, even if other agents act in between"),
            format!("ComplierAnswers({r}) [F= ComplierOnly({r})"),
        ));
        checks.push((
            format!("every result {r}'s allowed call can return is accepted until it comes back"),
            format!("ComplierResults({r}) [F= Policy"),
        ));
    }
    checks.push(("no agent is left waiting for a verdict (System can't deadlock)".into(), "System :[deadlock free [F]]".into()));
    checks.push(("the policy is deterministic, so each verdict is determined".into(), "Policy :[deterministic [FD]]".into()));
    for a in asserts {
        checks.push(("the spec's own assertion".into(), a.clone()));
    }
    let dot = dir.join("policy.dot");
    let mut args: Vec<String> = checks.iter().flat_map(|(_, a)| ["-csp_assertion".to_string(), a.clone()]).collect();
    args.extend(["-mc".into(), MAX_STATES.to_string(), "-nodead".into(), "-spdot".into(), dot.display().to_string()]);
    let out = run(probcli, &file, &args)?;
    let results = match verdicts(&out, checks.len()) {
        Some(results) => results,
        // Some assertion didn't parse: check each on its own, to say which.
        None => checks
            .iter()
            .map(|(_, a)| -> Result<(bool, String)> {
                let out = run(probcli, &file, &["-csp_assertion".into(), a.clone()])?;
                Ok(match verdicts(&out, 1) {
                    Some(mut v) => v.remove(0),
                    None => (false, errors(&out).unwrap_or_else(|| "ProB couldn't check it".into())),
                })
            })
            .collect::<Result<_>>()?,
    };
    for ((what, assertion), (passed, detail)) in checks.into_iter().zip(results) {
        report.checks.push(Check { what, assertion, passed, detail });
    }
    if !report.checks.iter().all(|c| c.passed) {
        return Ok(Err(report));
    }

    // 3. compilation
    if out.contains("model_check_incomplete") {
        report.problem = Some(format!("compile: the policy has more than {MAX_STATES} states"));
        return Ok(Err(report));
    }
    let dot = std::fs::read_to_string(&dot).context("ProB wrote no state space for the policy")?;
    let (root, labels, edges) = parse_dot(&dot);
    let root = root.ok_or_else(|| anyhow!("ProB's state space has no start for the policy"))?;
    let automaton = match determinise(root, &labels, &edges) {
        Ok(a) => a,
        Err(e) => {
            report.problem = Some(format!("compile: {e}"));
            return Ok(Err(report));
        }
    };
    report.admitted = true;
    Ok(Ok(Compiled { acts, roles: role_names, automaton, report }))
}

// The version probcli -version printed: `ProB 1.16.1-final`.
fn version(out: &str) -> Option<String> {
    let v = out.lines().find_map(|l| l.trim().strip_prefix("VERSION "))?.split_whitespace().next()?;
    Some(format!("ProB {v}"))
}

fn unique() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counterexamples_read_as_traces() {
        assert_eq!(counterexample("[GO:,tau,GO:,refuse,GO:,attempt.replaced,DEADLOCKS]"), "trace <refuse, attempt.replaced> then deadlock");
        assert_eq!(counterexample("[GO:,attempt.a]"), "trace <attempt.a>");
        assert_eq!(
            counterexample("[GO:,attempt.a,GO:,attempt.r,CANNOT_REFUSE_COMPL:,attempt.a,CANNOT_REFUSE:,allow,deny, At_last_step_specification_can_do_one_of:,deny.r,allow.r, Trace_of_the_left_specification:,GO:,attempt.a]"),
            "after trace <attempt.a, attempt.r> it refuses all of deny.r, allow.r, and must accept one"
        );
        assert_eq!(
            counterexample("[GO:,tau,GO:,allow.a,GO:,tau,GO:,allow.r,GO:,allow.r, At_last_step_specification_can_do_one_of:,allow.a, Trace_of_the_left_specification:,GO:,allow.a]"),
            "trace <allow.a, allow.r> then allow.r, where only allow.a may happen"
        );
    }

    #[test]
    fn verdicts_follow_the_checks() {
        let out = "x\nCHECKING CSP: A [T= B\n==> Model Check Successful\nCHECKING CSP: P :[ deadlock free [F] ]\n*** Model Check Counterexample: ***\n[GO:,a,DEADLOCKS]\n";
        let v = verdicts(out, 2).unwrap();
        assert_eq!(v[0], (true, String::new()));
        assert_eq!(v[1], (false, "trace <a> then deadlock".into()));
        assert!(verdicts(out, 3).is_none());
    }

    #[test]
    fn the_state_space_is_determinised() {
        // 0 -a-> 1, 0 -a-> 2 (nondeterministic), 1 -tau-> 3, 3 -b-> 0, 2 -c-> 0, 0 -tick-> 4
        let dot = r##"digraph visited_states {
root -> 0 [style = dotted, color = black, label="start_cspm_MAIN", fontsize=12];
root -> 9 [style = dotted, color = black, label="start_cspm((Other))", fontsize=12];
0 [shape=box, color="#99BF38", fontsize=12, penwidth=2, label="CSP: Start"];
0 -> 1 [color = "#006391", label="attempt.a", fontsize=12];
0 -> 2 [color = "#006391", label="attempt.a", fontsize=12];
1 -> 3 [color = "#006391", label="tau(hide(x))", fontsize=12];
3 -> 0 [color = "#006391", label="allow.a", fontsize=12];
2 -> 0 [color = "#006391", label="deny.a", fontsize=12];
0 -> 4 [color = "#006391", label="tick", fontsize=12];
}"##;
        let (root, labels, edges) = parse_dot(dot);
        assert_eq!(root, Some(0));
        let a = determinise(0, &labels, &edges).unwrap();
        assert_eq!(a.labels[0], "Start");
        let after = a.edges[0]["attempt.a"];
        assert_eq!(a.edges[after].keys().collect::<Vec<_>>(), ["allow.a", "deny.a"]);
        assert!(a.edges[0].contains_key("✓"));
    }

    #[test]
    fn specs_dont_define_the_system() {
        let spec = "datatype Act = a\nPolicy = STOP\nSystem = Agent\n";
        assert!(assemble(spec).unwrap_err().contains("delete the spec's Agent and System"));
        let spec = "datatype Act = a\ninclude \"patterns.csp\"\nPolicy = STOP\n";
        assert!(assemble(spec).unwrap_err().contains("for specs with roles"));
        let (text, roles, asserts) = assemble("datatype Role = w\nPolicy = STOP\nassert Policy [T= STOP\n").unwrap();
        assert!(roles && text.contains("channel refuse : Role") && asserts == ["Policy [T= STOP"]);
    }
}
