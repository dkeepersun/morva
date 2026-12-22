# Morva Language Context

Morva describes reviewable semantic models whose structured source is the shared truth for people, tools, and AI.

## Language

**State transition**:
An action's ordered change from a state satisfying its preconditions to a resulting state checked against its postconditions.
_Avoid_: Unordered update set, guaranteed-success function

**Preconditions**:
The `requires` predicates and action invariants that must hold before effects execute.
_Avoid_: Input validation

**Postconditions**:
The action invariants and `ensures` predicates that must hold after effects execute.
_Avoid_: Output validation

**Obvious contradiction**:
A set of predicates whose unsatisfiability follows from resolved literal facts or bounded linear reasoning in one state phase, without symbolic execution or general theorem proving.
_Avoid_: Formal proof, complete contradiction detection

**One-step proof**:
Evidence that every run of one action that starts valid, passes its preconditions, and stays in numeric range also satisfies its postconditions.
_Avoid_: Verified system, correctness proof

**Initial state**:
A state in which the entity invariants hold and every lifecycle field is in an `initial` state.
_Avoid_: Default values, scenario givens

**Any-steps proof**:
A one-step proof for every state that some sequence of runs reaches from an initial state.
_Avoid_: Model checking result, proof of termination

**Fact**:
A rule the prover derived from the model and proved for every reachable state; it is evidence, not part of the model.
_Avoid_: Invariant
