#!/usr/bin/env python3
"""Mutation gate for the pinned module set (rhoella/rhoella-rs#127).

Reads ``mutants.out/outcomes.json`` (cargo-mutants' machine-readable
report) and decides whether the gate passes:

* the baseline tests must pass;
* no mutant may be missed (a surviving mutant means the pinned tests
  stopped catching a mutation — a regression);
* timeouts count as caught: the mutated code made the tests hang or
  blow past the test timeout, which is a detected mutant;
* a mutant that failed to build or errored is a gate failure (the
  pinned module set must build).

Usage: python3 tools/mutation_gate.py [mutants.out/outcomes.json]
"""

import json
import sys


def mutant_name(outcome):
    scenario = outcome.get("scenario")
    if isinstance(scenario, dict) and "Mutant" in scenario:
        return scenario["Mutant"].get("name", "?")
    return str(scenario)


def main(argv):
    path = argv[1] if len(argv) > 1 else "mutants.out/outcomes.json"
    try:
        with open(path, encoding="utf-8") as handle:
            data = json.load(handle)
    except (OSError, ValueError) as error:
        print(f"mutation gate: cannot read {path}: {error}")
        return 1
    outcomes = data.get("outcomes", [])
    baseline = [o for o in outcomes if o.get("scenario") == "Baseline"]
    if not baseline or baseline[0].get("summary") != "Success":
        print("mutation gate: the baseline tests did not pass")
        return 1
    mutants = [o for o in outcomes if o.get("scenario") != "Baseline"]
    caught = [o for o in mutants if o.get("summary") == "CaughtMutant"]
    timeout = [o for o in mutants if o.get("summary") == "Timeout"]
    missed = [o for o in mutants if o.get("summary") == "MissedMutant"]
    unviable = [o for o in mutants if o.get("summary") == "Unviable"]
    failed = [
        o
        for o in mutants
        if o.get("summary") not in ("CaughtMutant", "Timeout", "MissedMutant", "Unviable")
    ]
    print(
        f"mutation gate: {len(mutants)} mutants — {len(caught)} caught, "
        f"{len(timeout)} timeout (counted as caught), {len(missed)} missed, "
        f"{len(unviable)} unviable, {len(failed)} failed"
    )
    for outcome in missed:
        print(f"  MISSED: {mutant_name(outcome)}")
    for outcome in failed:
        print(f"  FAILED ({outcome.get('summary')}): {mutant_name(outcome)}")
    if missed or failed:
        print("mutation gate: FAILED — fix the tests or the code; never widen the pinned set silently")
        return 1
    print("mutation gate: ok")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
