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
