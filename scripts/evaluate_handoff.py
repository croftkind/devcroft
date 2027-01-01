"""Offline sensitivity analysis for task 118. No model, network or transcript input."""

from dataclasses import dataclass, fields, replace
from math import ceil
from typing import Optional


@dataclass(frozen=True)
class Boundary:
    workspace: int = 1
    conversation: int = 1
    sequence: int = 44
    source_revision: int = 1
    checkpoint: int = 1
    authorization: int = 1
    profile: int = 1
    account: int = 1
    model: int = 1
    destination: int = 1
    configuration: int = 1
    working_directory: int = 1
    checkout_set: int = 1
    tasks: int = 1
    artifacts: int = 1
    pull_requests: int = 1
    policy: int = 1
    cancellation_epoch: int = 1
    cleanup_epoch: int = 1


def reusable(start, completion, admission):
    return start == completion == admission


def check_invalidation():
    initial = Boundary()
    assert reusable(initial, initial, initial)
    for field in fields(initial):
        changed = replace(initial, **{field.name: getattr(initial, field.name) + 1})
        # Races during generation, after completion and an intervening change.
        assert not reusable(initial, changed, changed)
        assert not reusable(initial, initial, changed)
        assert not reusable(initial, changed, initial)


@dataclass(frozen=True)
class Opportunity:
    case: str
    return_seconds: Optional[float]
    large: bool = True
    milestone: bool = False
    requests_summary: bool = True
    changed: Optional[str] = None


# Independent opportunities following a settled turn. A quick switch never
# requests a summary. A return records its last change before admission.
CASES = [
    Opportunity("cold-wake", 7200, milestone=True),
    Opportunity("cold-wake", 4000, changed="authorization"),
    Opportunity("quick-switch", 0.3, milestone=True, requests_summary=False),
    Opportunity("quick-switch", 2, requests_summary=False),
    Opportunity("no-return", None, milestone=True),
    Opportunity("no-return", None),
    Opportunity("corrections", 42, changed="source_revision"),
    Opportunity("corrections", 90, milestone=True, changed="sequence"),
    Opportunity("corrections", 31),
    Opportunity("tool-output", 32, milestone=True),
    Opportunity("tool-output", 35, changed="tasks"),
    *(Opportunity("rollovers", delay, milestone=True) for delay in [1, 4, 30, 60, 600]),
    Opportunity("milestone", 3, large=False, milestone=True),
    Opportunity("milestone", 180, large=False, milestone=True, changed="artifacts"),
]


def simulate(trigger, seconds):
    starts = hits = stale = late = requests = 0
    waits = []
    for case in CASES:
        delay = None
        if trigger == "idle" and case.large:
            delay = 30
        if trigger == "milestone" and case.milestone:
            delay = 0
        returned = case.return_seconds is not None
        wanted = returned and case.requests_summary
        requests += wanted
        started = delay is not None and (not returned or delay < case.return_seconds)
        hit = False
        if started:
            starts += 1
            if wanted:
                source = Boundary()
                current = replace(source, **{case.changed: 99}) if case.changed else source
                if not reusable(source, source, current):
                    stale += 1
                elif delay + seconds > case.return_seconds:
                    late += 1
                else:
                    hits += 1
                    hit = True
        if wanted:
            waits.append(0 if hit else seconds)
    waits.sort()
    unused = starts - hits
    calls = starts + requests - hits
    assert calls - requests == unused
    assert sum(waits) + hits * seconds == requests * seconds
    print(f"{trigger:10} {seconds:4.1f} {requests:4} {starts:4} {hits:4} {stale:5} "
          f"{late:4} {unused:6} {calls:5} {hits * seconds:6.1f} "
          f"{waits[ceil(len(waits)*0.5)-1]:4.1f} {waits[ceil(len(waits)*0.95)-1]:4.1f}")


if __name__ == "__main__":
    check_invalidation()
    print(f"{len(CASES)} synthetic opportunities. Durations in seconds.")
    print("trigger    time  req   bg hits stale late unused calls  saved  p50  p95")
    for duration in (0.5, 2, 10):
        for strategy in ("on-demand", "idle", "milestone"):
            simulate(strategy, duration)
