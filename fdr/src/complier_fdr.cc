// complier-fdr: FDR's side of complier's daemon. FDR loads a policy, proves it and compiles it into
// the automaton the daemon walks; complier never interprets CSP itself.
//
//   complier-fdr compile SPEC.csp [--max-states N]
//
// SPEC.csp defines `Act` (the actions), `Value` (what a call can return), `Returns(x)` (the values
// action x's calls return), `Policy`, a process over the prelude's channels, usually built from
// Permit and Deny, and, explicitly, the agent and the system it runs in:
//
//   Agent  = ControllableCHAOS
//   System = prioritise(Agent [| {|attempt, allow, deny, result, refuse|} |] ComplierGuard(Policy),
//                       <{|attempt|}, {refuse}>)
//
// With roles (the spec declares `datatype Role`), every event carries the role that made it
// (attempt.r.x, result.r.x.v, refuse.r), Permit and Deny take the role first, Permit(r, x, P), and
// each agent is its own ControllableCHAOS:
//
//   Agent  = ||| r : Role @ ControllableCHAOS(r)
//   System = prioritise(Agent [| {|attempt, allow, deny, result, refuse|} |] ComplierGuard(Policy),
//                       <{|attempt|}, {|refuse|}>)
//
// It may also hold its own assertions (over `System`). complier-fdr appends the prelude, then:
//
//   1. admission: Agent is ControllableCHAOS and System is Agent against ComplierGuard(Policy) as
//      above (each is checked equal to the standard one in failures-divergences, both ways), so
//      every property is proven against the most general agent; the policy answers every attempt it
//      takes with allow or deny, and then accepts every value that call can return
//      (ComplierHandshake [FD= Policy); System can't deadlock; Policy is deterministic; and every
//      assertion in SPEC.csp passes. With roles and `finish` in Act, also: if an agent's last allowed
//      action wasn't finish and it has no call of its own running, it must be allowed to do something
//      (ComplierNoStuck [F= Policy, on a second load of the spec where a Deny's attempt is `tried`, so
//      an `attempt` is one the policy can allow). A failure comes back with FDR's counterexample trace.
//   2. compilation: normal(Policy), walked breadth first. The daemon gets every state and transition.
//      A refusal (an attempt the current state doesn't offer) leaves the state where it is, which is
//      what ComplierGuard(Policy) = Policy ||| RUN({refuse}) under prioritise means; so the automaton
//      needs no refuse edges, only the policy's own.
//
// Prints one JSON object on stdout. Exit codes: 0 admitted, 2 usage, 3 no FDR licence, 4 the spec
// doesn't load or compile, 5 not admitted, 6 the compiled policy broke an invariant (not normalised,
// an event outside attempt/allow/deny, too many states).
//
// FDR is not part of complier: build this against your own FDR install and licence (fdr/README.md).
#include <fdr/fdr.h>

#include <algorithm>
#include <cstdio>
#include <deque>
#include <fstream>
#include <iostream>
#include <map>
#include <memory>
#include <regex>
#include <sstream>
#include <string>
#include <unordered_map>
#include <vector>

namespace
{
enum ExitCode
{
    EXIT_ADMITTED = 0,
    EXIT_USAGE = 2,
    EXIT_NO_LICENSE = 3,
    EXIT_LOAD_ERROR = 4,
    EXIT_NOT_ADMITTED = 5,
    EXIT_INVARIANT = 6,
};

// What a spec must say about the agent and the system, verbatim: one agent, or one per role.
const char* const SHAPE =
    "A spec defines its agent and system explicitly: Agent = ControllableCHAOS and "
    "System = prioritise(Agent [| {|attempt, allow, deny, result, refuse|} |] ComplierGuard(Policy), "
    "<{|attempt|}, {refuse}>).";
const char* const ROLE_SHAPE =
    "A spec with roles defines one agent per role, and the system, explicitly: "
    "Agent = ||| r : Role @ ControllableCHAOS(r) and "
    "System = prioritise(Agent [| {|attempt, allow, deny, result, refuse|} |] ComplierGuard(Policy), "
    "<{|attempt|}, {|refuse|}>).";

// The prelude every spec is loaded with: the paper's encoding, as CSPm.
const char* const PRELUDE = R"csp(
-- complier prelude, appended to the spec by complier-fdr.
external prioritise
transparent normal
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
ComplierGuard(W) = W ||| RUN({refuse})
-- The spec defines Agent and System itself; admission checks they are these. A refusal happens only
-- when no attempt can.
ComplierSystem = prioritise(ControllableCHAOS [| {|attempt, allow, deny, result, refuse|} |] ComplierGuard(Policy), <{|attempt|}, {refuse}>)
-- What a well-formed policy may do: take an attempt, answer exactly it, and if it allowed the call,
-- accept whatever the call returns.
ComplierHandshake = STOP |~| SKIP |~| (|~| x:Act @ attempt.x -> (deny.x -> ComplierHandshake |~| allow.x -> ([] v : Returns(x) @ result.x.v -> ComplierHandshake)))
)csp";

// The prelude for a spec that declares `datatype Role`: the paper's encoding, where every event
// carries the role that made it and each role is its own ControllableCHAOS.
const char* const ROLE_PRELUDE = R"csp(
-- complier prelude (with roles), appended to the spec by complier-fdr.
external prioritise
transparent normal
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
ComplierGuard(W) = W ||| RUN({|refuse|})
-- The spec defines Agent and System itself; admission checks they are these: one agent per role,
-- against the guarded policy. A refusal happens only when no attempt can.
ComplierAgent = ||| r : Role @ ControllableCHAOS(r)
ComplierSystem = prioritise(ComplierAgent [| {|attempt, allow, deny, result, refuse|} |] ComplierGuard(Policy), <{|attempt|}, {|refuse|}>)
-- What a well-formed policy may do: take one attempt, answer exactly it, and if it allowed the call,
-- accept whatever the call returns, before the next attempt (by any role).
ComplierHandshake = STOP |~| SKIP |~| (|~| r:Role, x:Act @ attempt.r.x -> (deny.r.x -> ComplierHandshake |~| allow.r.x -> ([] v : Returns(x) @ result.r.x.v -> ComplierHandshake)))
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
)csp";

// The Deny of ROLE_PRELUDE, and the one the no-stuck check loads instead: a denied attempt is
// `tried`, so every `attempt` left in the policy is one it can allow.
const char* const ROLE_DENY = "Deny(r, x, P)   = attempt.r.x -> deny.r.x -> P";
const char* const TRIED_DENY = "channel tried : Role.Act\nDeny(r, x, P)   = tried.r.x -> deny.r.x -> P";

// If an agent's last allowed action wasn't finish and it has no call of its own running, it must be
// allowed to do something. B: roles with a call of their own running (attempt or tried, until its
// deny or result). F: roles whose last allowed action was finish (it changes on a result: a denied
// call isn't allowed). I: the instant between an attempt and its verdict, which the daemon answers
// together: nobody is owed anything there. Every other role is owed a move: the policy can't refuse
// all of its attempts.
const char* const NO_STUCK = R"csp(
ComplierNoStuck = ComplierTrack({}, {}, false)
ComplierTrack(B, F, I) =
    ((if I then STOP else ([] r : diff(Role, union(B, F)) @ (|~| x : Act @ attempt.r.x -> ComplierNext(B, F, attempt.r.x))))
     [] (STOP |~| (|~| e : Events @ e -> ComplierNext(B, F, e))))
    |~| SKIP
ComplierNext(B, F, e) = let (B2, F2, I2) = complier_after(B, F, e) within ComplierTrack(B2, F2, I2)
complier_after(B, F, attempt.r.x)  = (union(B, {r}), F, true)
complier_after(B, F, tried.r.x)    = (union(B, {r}), F, true)
complier_after(B, F, deny.r.x)     = (diff(B, {r}), F, false)
complier_after(B, F, result.r.x.v) = (diff(B, {r}), if x == finish then union(F, {r}) else diff(F, {r}), false)
complier_after(B, F, _)            = (B, F, false)
)csp";

// complier's pattern library (patterns/patterns.csp), built in by fdr/build-complier-fdr.sh. A spec
// with roles gets it with `include "patterns.csp"`.
const char* const PATTERNS =
#include "patterns.inc"
    ;
const char* const PATTERNS_FILE = "patterns.csp";

std::string json_escape(const std::string& text)
{
    std::string out;
    for (char c : text)
    {
        switch (c)
        {
            case '"': out += "\\\""; break;
            case '\\': out += "\\\\"; break;
            case '\n': out += "\\n"; break;
            case '\r': out += "\\r"; break;
            case '\t': out += "\\t"; break;
            default:
                if (static_cast<unsigned char>(c) < 0x20)
                {
                    char buf[8];
                    std::snprintf(buf, sizeof buf, "\\u%04x", c);
                    out += buf;
                }
                else
                    out += c;
        }
    }
    return out;
}

std::string json_quoted(const std::string& text) { return "\"" + json_escape(text) + "\""; }

std::string json_list(const std::vector<std::string>& items)
{
    std::string out = "[";
    for (size_t i = 0; i < items.size(); ++i)
        out += (i ? "," : "") + json_quoted(items[i]);
    return out + "]";
}

using NodePtr = std::shared_ptr<FDR::LTS::Node>;

struct NodeHash
{
    size_t operator()(const NodePtr& node) const { return node->hash_code(); }
};

struct NodeEqual
{
    bool operator()(const NodePtr& a, const NodePtr& b) const { return *a == *b; }
};

struct Check
{
    std::string what;     // what it means for the policy
    std::string text;     // the assertion as FDR prints it
    bool passed;
    std::string detail;   // the counterexample trace, or an error
};

class Compiler
{
public:
    explicit Compiler(std::shared_ptr<FDR::Session> session) : session_(session) {}

    int run(const std::string& spec_path, size_t max_states)
    {
        int code = load(spec_path);
        if (code == EXIT_ADMITTED)
            code = admit();
        if (code == EXIT_ADMITTED)
            code = compile(max_states);
        print(code);
        return code;
    }

private:
    std::string event_name(FDR::LTS::CompiledEvent event) const { return event_name(*session_, event); }

    static std::string event_name(FDR::Session& session, FDR::LTS::CompiledEvent event)
    {
        if (event == FDR::LTS::TAU)
            return "τ";
        return session.uncompile_event(event)->to_string();
    }

    void fail(const std::string& stage, const std::string& message)
    {
        error_stage_ = stage;
        error_ = message;
    }

    int load(const std::string& spec_path)
    {
        std::ifstream in(spec_path);
        if (!in)
        {
            fail("load", "cannot read " + spec_path);
            return EXIT_LOAD_ERROR;
        }
        std::stringstream source;
        source << in.rdbuf();
        // A spec has roles if it declares the datatype Role (at the start of a line).
        static const std::regex role_decl("(^|\n)[ \t]*datatype[ \t]+Role\\b");
        roles_declared_ = std::regex_search(source.str(), role_decl);
        std::stringstream text;
        text << source.str() << "\n" << (roles_declared_ ? ROLE_PRELUDE : PRELUDE);
        // `include "patterns.csp"` is the pattern library; FDR opens included files from these strings,
        // resolved next to the spec. Its patterns carry roles, so a spec without them can't use it.
        static const std::regex library_include("(^|\n)[ \t]*include[ \t]+\"patterns\\.csp\"");
        if (std::regex_search(source.str(), library_include) && !roles_declared_)
        {
            fail("load", "the pattern library (include \"patterns.csp\") is for specs with roles: declare datatype Role");
            return EXIT_LOAD_ERROR;
        }
        size_t slash = spec_path.find_last_of('/');
        std::string library_path = (slash == std::string::npos ? "" : spec_path.substr(0, slash + 1)) + PATTERNS_FILE;
        spec_path_ = spec_path;
        source_ = source.str();
        library_path_ = library_path;
        try
        {
            warnings_ = session_->load_strings_as_file(spec_path, {{spec_path, text.str()}, {library_path, PATTERNS}});
            acts_ = members("Act");
            if (roles_declared_)
                roles_ = members("Role");
        }
        catch (const FDR::Error& error)
        {
            std::string message = error.what();
            if (message.find("Agent is not in scope") != std::string::npos ||
                message.find("System is not in scope") != std::string::npos)
                message += ". " + std::string(roles_declared_ ? ROLE_SHAPE : SHAPE);
            fail("load", message);
            return EXIT_LOAD_ERROR;
        }
        if (acts_.empty())
        {
            fail("load", "Act must have at least one value");
            return EXIT_LOAD_ERROR;
        }
        if (roles_declared_ && roles_.empty())
        {
            fail("load", "Role must have at least one value");
            return EXIT_LOAD_ERROR;
        }
        for (const char* name : {"Policy", "Agent", "System"})
        {
            try
            {
                session_->parse_assertion(std::string(name) + " :[deadlock free [F]]");
            }
            catch (const FDR::Error&)
            {
                fail("load", std::string("the spec must define ") + name + ". " + (roles_declared_ ? ROLE_SHAPE : SHAPE));
                return EXIT_LOAD_ERROR;
            }
        }
        return EXIT_ADMITTED;
    }

    // The values of a set, as FDR prints them: `{a, b}` -> [a, b].
    std::vector<std::string> members(const std::string& set)
    {
        std::string value = session_->evaluate_expression("seq(" + set + ")", nullptr).result();
        std::vector<std::string> out;
        if (value.size() < 2)
            return out;
        std::string inner = value.substr(1, value.size() - 2);  // strip < >
        std::stringstream parts(inner);
        std::string part;
        while (std::getline(parts, part, ','))
        {
            // FDR wraps long values over several lines, so trim every kind of whitespace.
            size_t a = part.find_first_not_of(" \t\r\n"), b = part.find_last_not_of(" \t\r\n");
            if (a != std::string::npos)
                out.push_back(part.substr(a, b - a + 1));
        }
        return out;
    }

    static std::string counterexample(FDR::Session& session, const FDR::Assertions::Assertion& assertion)
    {
        for (const auto& c : assertion.counterexamples())
        {
            std::shared_ptr<FDR::Assertions::Behaviour> behaviour;
            FDR::LTS::CompiledEvent extra = FDR::LTS::INVALID_EVENT;
            if (auto p = std::dynamic_pointer_cast<FDR::Assertions::PropertyCounterexample>(c))
                behaviour = p->behaviour();
            else if (auto r = std::dynamic_pointer_cast<FDR::Assertions::RefinementCounterexample>(c))
            {
                behaviour = r->implementation_behaviour();
                if (auto t = std::dynamic_pointer_cast<FDR::Assertions::TraceCounterexample>(c))
                    extra = t->error_event();
            }
            if (!behaviour)
                continue;
            std::string trace;
            for (FDR::LTS::CompiledEvent event : behaviour->trace())
                if (event != FDR::LTS::INVALID_EVENT)
                    trace += (trace.empty() ? "" : ", ") + event_name(session, event);
            std::string out = "trace <" + trace + ">";
            if (extra != FDR::LTS::INVALID_EVENT)
                out += " then " + event_name(session, extra);
            return out;
        }
        return "";
    }

    bool check(const std::string& what, const std::shared_ptr<FDR::Assertions::Assertion>& assertion)
    {
        return check(*session_, what, assertion);
    }

    bool check(FDR::Session& session, const std::string& what, const std::shared_ptr<FDR::Assertions::Assertion>& assertion)
    {
        Check c{what, assertion->to_string(), false, ""};
        try
        {
            assertion->execute(nullptr);
            c.passed = assertion->passed();
            if (!c.passed)
                c.detail = counterexample(session, *assertion);
        }
        catch (const FDR::Error& error)
        {
            c.detail = error.what();
        }
        checks_.push_back(c);
        return c.passed;
    }

    bool check(const std::string& what, const std::string& text)
    {
        try
        {
            return check(what, session_->parse_assertion(text).result());
        }
        catch (const FDR::Error& error)
        {
            checks_.push_back(Check{what, text, false, error.what()});
            return false;
        }
    }

    // a and b are the same process: each refines the other in failures-divergences.
    bool equal(const std::string& what, const std::string& a, const std::string& b)
    {
        bool ok = check(what, b + " [FD= " + a);
        return check(what, a + " [FD= " + b) && ok;
    }

    int admit()
    {
        // Every check runs, so the report says everything that's wrong at once.
        bool ok = roles_declared_
                      ? equal("Agent is one ControllableCHAOS per role, each the most general agent", "Agent", "ComplierAgent")
                      : equal("Agent is ControllableCHAOS, the most general agent", "Agent", "ControllableCHAOS");
        ok = equal("System is Agent against the guarded policy, refusing only when no attempt can",
                   "System", "ComplierSystem") && ok;
        if (!roles_declared_)
            ok = check("every attempt the policy takes is answered with allow or deny, and every result an allowed call can return is accepted", "ComplierHandshake [FD= Policy") && ok;
        // With roles, agents act at the same time: each role's calls follow the handshake on their own,
        // and another agent may act between a role's attempt and its answer, or while its call runs.
        for (const std::string& r : roles_)
        {
            ok = check("every attempt the policy takes from " + r + " is answered with allow or deny before " + r +
                           "'s next attempt, even if other agents act in between",
                       "ComplierAnswers(" + r + ") [F= ComplierOnly(" + r + ")") && ok;
            ok = check("every result " + r + "'s allowed call can return is accepted until it comes back",
                       "ComplierResults(" + r + ") [F= Policy") && ok;
        }
        ok = check("no agent is left waiting for a verdict (System can't deadlock)", "System :[deadlock free [F]]") && ok;
        ok = check("the policy is deterministic, so each verdict is determined", "Policy :[deterministic [FD]]") && ok;
        if (roles_declared_ && std::find(acts_.begin(), acts_.end(), "finish") != acts_.end())
            ok = no_stuck() && ok;
        for (const auto& assertion : session_->assertions())
            ok = check("the spec's own assertion", assertion) && ok;
        return ok ? EXIT_ADMITTED : EXIT_NOT_ADMITTED;
    }

    // The no-stuck rule, on a second load of the spec whose Deny makes a denied attempt `tried`.
    bool no_stuck()
    {
        const std::string what = "if an agent's last allowed action wasn't finish and it has no call of its own running, "
                                 "it must be allowed to do something";
        const std::string text = "ComplierNoStuck [F= Policy";
        std::string prelude = ROLE_PRELUDE;
        size_t at = prelude.find(ROLE_DENY);
        prelude.replace(at, std::string(ROLE_DENY).size(), TRIED_DENY);
        try
        {
            FDR::Session copy;
            copy.load_strings_as_file(spec_path_, {{spec_path_, source_ + "\n" + prelude + NO_STUCK}, {library_path_, PATTERNS}});
            return check(copy, what, copy.parse_assertion(text).result());
        }
        catch (const FDR::Error& error)
        {
            checks_.push_back(Check{what, text, false, error.what()});
            return false;
        }
    }

    int compile(size_t max_states)
    {
        std::shared_ptr<FDR::LTS::Machine> machine;
        try
        {
            machine = session_->evaluate_process("normal(Policy)", FDR::LTS::SemanticModel::Failures, nullptr).result();
        }
        catch (const FDR::Error& error)
        {
            fail("compile", error.what());
            return EXIT_LOAD_ERROR;
        }

        std::unordered_map<NodePtr, size_t, NodeHash, NodeEqual> index;
        std::vector<NodePtr> nodes;
        std::deque<NodePtr> queue;
        NodePtr root = machine->root_node();
        index[root] = 0;
        nodes.push_back(root);
        queue.push_back(root);
        while (!queue.empty())
        {
            NodePtr node = queue.front();
            queue.pop_front();
            size_t from = index[node];
            for (const FDR::LTS::Transition& transition : machine->transitions(*node))
            {
                FDR::LTS::CompiledEvent event = transition.event();
                std::string name = event_name(event);
                if (event == FDR::LTS::TAU || machine->afters(*node, event).size() != 1)
                {
                    fail("compile", "normal(Policy) isn't normalised at state " + std::to_string(from));
                    return EXIT_INVARIANT;
                }
                bool protocol = name.compare(0, 8, "attempt.") == 0 || name.compare(0, 6, "allow.") == 0 ||
                                name.compare(0, 5, "deny.") == 0 || name.compare(0, 7, "result.") == 0 || name == "✓";
                if (!protocol)
                {
                    fail("compile", "the policy performs " + name +
                                        "; a policy may only use attempt, allow, deny and result (and terminate)");
                    return EXIT_INVARIANT;
                }
                const NodePtr& destination = transition.destination();
                auto found = index.find(destination);
                size_t to;
                if (found != index.end())
                    to = found->second;
                else
                {
                    if (nodes.size() >= max_states)
                    {
                        fail("compile", "the policy has more than " + std::to_string(max_states) + " states");
                        return EXIT_INVARIANT;
                    }
                    to = nodes.size();
                    index[destination] = to;
                    nodes.push_back(destination);
                    queue.push_back(destination);
                }
                transitions_.push_back("{\"from\":" + std::to_string(from) + ",\"event\":" + json_quoted(name) +
                                       ",\"to\":" + std::to_string(to) + "}");
            }
        }
        for (const NodePtr& node : nodes)
        {
            std::shared_ptr<FDR::Evaluator::ProcessName> label = session_->machine_node_name(*machine, *node);
            states_.push_back(label ? label->to_string() : "");
        }
        return EXIT_ADMITTED;
    }

    void print(int code) const
    {
        std::ostringstream out;
        out << "{\"fdr\":" << json_quoted(FDR::version()) << ",\"admitted\":" << (code == EXIT_ADMITTED ? "true" : "false");
        if (!error_.empty())
            out << ",\"error\":{\"stage\":" << json_quoted(error_stage_) << ",\"message\":" << json_quoted(error_) << "}";
        out << ",\"warnings\":" << json_list(warnings_)
            << ",\"acts\":" << json_list(acts_) << ",\"roles\":" << json_list(roles_) << ",\"checks\":[";
        for (size_t i = 0; i < checks_.size(); ++i)
        {
            const Check& c = checks_[i];
            out << (i ? "," : "") << "{\"what\":" << json_quoted(c.what) << ",\"assertion\":" << json_quoted(c.text)
                << ",\"passed\":" << (c.passed ? "true" : "false") << ",\"detail\":" << json_quoted(c.detail) << "}";
        }
        out << "]";
        if (code == EXIT_ADMITTED)
        {
            out << ",\"automaton\":{\"root\":0,\"states\":" << json_list(states_) << ",\"transitions\":[";
            for (size_t i = 0; i < transitions_.size(); ++i)
                out << (i ? "," : "") << transitions_[i];
            out << "]}";
        }
        out << "}";
        std::cout << out.str() << std::endl;
    }

    std::shared_ptr<FDR::Session> session_;
    std::string spec_path_, source_, library_path_;
    std::vector<std::string> warnings_, acts_, roles_, states_, transitions_;
    bool roles_declared_ = false;
    std::vector<Check> checks_;
    std::string error_stage_, error_;
};

int usage()
{
    std::cerr << "usage: complier-fdr compile SPEC.csp [--max-states N]\n"
                 "  SPEC defines Act, Value, Returns(x) and Policy over attempt, allow, deny : Act and result : Act.Value,\n"
                 "  then Agent = ControllableCHAOS and System = prioritise(Agent [| {|attempt, allow, deny, result, refuse|} |]\n"
                 "  ComplierGuard(Policy), <{|attempt|}, {refuse}>).\n"
                 "  With datatype Role, events carry the role (attempt.r.x), Agent = ||| r : Role @ ControllableCHAOS(r),\n"
                 "  and System's refusals are {|refuse|}.\n";
    return EXIT_USAGE;
}

int real_main(int argc, char** argv)
{
    if (argc < 3 || std::string(argv[1]) != "compile")
        return usage();
    std::string spec = argv[2];
    size_t max_states = 100000;
    for (int i = 3; i < argc; ++i)
    {
        std::string arg = argv[i];
        if (arg == "--max-states" && i + 1 < argc)
            max_states = std::stoul(argv[++i]);
        else
            return usage();
    }
    if (!FDR::has_valid_license())
    {
        std::cout << "{\"fdr\":" << json_quoted(FDR::version())
                  << ",\"admitted\":false,\"error\":{\"stage\":\"license\",\"message\":\"FDR has no valid licence. "
                     "complier uses your own copy of FDR: run `refines` or FDR once to get a licence (free for "
                     "academic and personal research; see https://cocotec.io/fdr/licensing.html).\"}}"
                  << std::endl;
        return EXIT_NO_LICENSE;
    }
    Compiler compiler(std::make_shared<FDR::Session>());
    return compiler.run(spec, max_states);
}

}  // namespace

int main(int argc, char** argv)
{
    FDR::library_init(&argc, &argv);
    int code = real_main(argc, argv);
    FDR::library_exit();
    return code;
}
