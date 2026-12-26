#!/usr/bin/env python3
"""Run Oura's Popsicle (cycle / ovulation) TorchScript model on one cycle and
print its outputs by name, with the codes decoded.

You supply the model file; it is Oura's and is not in this repo. Versions 1.6.0
and 1.9.1 are supported. This is a research tool. It is not birth control and
must not be used to avoid or plan a pregnancy. The model's per-day risk output
(1.9.1) is left out for that reason.

With no --input it runs a made-up 30-night cycle. --input takes a JSON object
with any of these keys; keys left out keep the default shown in DEFAULTS, and
null means missing:

  highest_temperature, average_breath_rate, average_heart_rate
      one value per night from cycle day 1: °C, breaths/min, bpm. All three are
      needed, with the same length (1-67)
  age, typical_cycle_length, typical_luteal_length    years, days, days
  hormones, complete_cycle                            0 or 1
  cycle_lengths, follicular_lengths                   past cycles, days
  positive_lh_test_days                               cycle days (day 1 = first)
  emergency_contraception_days                        cycle days (1.9.1 only)

What the inputs, rules and codes mean: docs/algorithms/popsicle.md

Usage: python tools/run_popsicle.py MODEL.pt [--input cycle.json] [--json]
"""
import argparse
import json
import math
import sys
from pathlib import Path

import torch

try:
    from torch.jit import load as load_script
except ImportError:  # newer torch no longer re-exports it
    from torch.jit._serialization import load as load_script

MAX_NIGHTS = 67
NIGHTLY = ("highest_temperature", "average_breath_rate", "average_heart_rate")
SCALARS = ("complete_cycle", "age", "typical_cycle_length", "typical_luteal_length", "hormones")
LISTS = ("cycle_lengths", "follicular_lengths", "positive_lh_test_days")
DEFAULTS = {
    "complete_cycle": 0, "age": 30, "typical_cycle_length": 28,
    "typical_luteal_length": 13, "hormones": 0,
    "cycle_lengths": [], "follicular_lengths": [], "positive_lh_test_days": [],
    "emergency_contraception_days": [],
}

OUTPUTS = ["ovulation", "period", "method", "ovulation_confirmed", "exclusion",
           "future_cycles", "min_follicular_length", "detections", "not_confirmed_reasons",
           "risk", "confirmation_transitions", "exclusion_tags"]  # 1.6.0 stops after the 9th
METHOD = {0: "physiology", 1: "calendar", 2: "lh"}
CONFIRMED = {0: "not confirmed", 1: "medium confidence", 2: "high confidence"}
EXCLUSION = {0: "none", 1: "hormones", 2: "insufficient data", 4: "invalid lengths",
             5: "past predicted period", 6: "invalid age", 7: "invalid typical cycle length",
             8: "invalid typical luteal length", 9: "missing data after confirmation"}
REASON_BITS = {1: "not attempted", 2: "no valid temperature", 4: "ovulation too recent",
               8: "detections not strong", 16: "no temperature today", 32: "period in past"}
# one bitmask per pair: which ovulation day was tested, against which confidence level
REASON_SLOTS = ["physiology/medium", "physiology/high", "lh/medium", "lh/high"]
TAG = {0: "emergency contraception",
       1: "temperature missing", 2: "temperature rejected",
       3: "breath rate missing", 4: "breath rate rejected",
       5: "heart rate missing", 6: "heart rate rejected"}


def made_up_cycle():
    """30 invented nights: flat temperature, then +0.3 °C from day 16."""
    nights = range(30)
    return {
        "highest_temperature": [36.35 + 0.05 * math.sin(d / 1.7) + (0.3 if d >= 15 else 0.0) for d in nights],
        "average_breath_rate": [14.5 + 0.4 * math.sin(d / 3.1) for d in nights],
        "average_heart_rate": [58.0 + 2.0 * math.sin(d / 2.7) + (2.0 if d >= 15 else 0.0) for d in nights],
        "cycle_lengths": [28, 27, 29],
        "follicular_lengths": [15, 14, 16],
    }


def f32(values):
    return torch.tensor([math.nan if v is None else float(v) for v in values], dtype=torch.float32)


def build_inputs(cycle, version):
    unknown = set(cycle) - set(DEFAULTS) - set(NIGHTLY)
    if unknown:
        sys.exit(f"unknown input key(s): {', '.join(sorted(unknown))}")
    missing = [k for k in NIGHTLY if k not in cycle]
    if missing:
        sys.exit(f"missing nightly series: {', '.join(missing)}")
    lengths = {len(cycle[k]) for k in NIGHTLY}
    if len(lengths) != 1 or not 1 <= max(lengths) <= MAX_NIGHTS:
        sys.exit(f"the three nightly series must have the same length, 1 to {MAX_NIGHTS} nights")
    cycle = {**DEFAULTS, **cycle}
    if cycle["age"] is None:
        sys.exit("age is needed; the model has no working default for it")
    if cycle["complete_cycle"] and version == "1.6.0" and lengths == {1}:
        sys.exit("1.6.0 leaves out the last night of a complete cycle; give at least 2 nights")
    inputs = {k: f32([cycle[k]]) for k in SCALARS}
    inputs.update({k: f32(cycle[k]) for k in LISTS + NIGHTLY})
    ec_days = cycle["emergency_contraception_days"]
    if version == "1.9.1":
        # rows are [type, cycle day, duration]; the model sets the duration itself
        inputs["exclusion_tags"] = torch.tensor(
            [[0.0, float(d), 0.0] for d in ec_days], dtype=torch.float32).reshape(-1, 3)
    elif ec_days:
        sys.exit("emergency_contraception_days needs model 1.9.1")
    return inputs


def number(x):
    return None if math.isnan(x) else round(x, 4)


def code(x, names):
    return None if math.isnan(x) else names.get(int(x), f"unknown code {int(x)}")


def decode(raw):
    out = {name: t.detach().reshape(-1).tolist() for name, t in zip(OUTPUTS, raw)}
    for name in ("ovulation", "period", "min_follicular_length"):
        out[name] = number(out[name][0])
    out["method"] = code(out["method"][0], METHOD)
    out["ovulation_confirmed"] = code(out["ovulation_confirmed"][0], CONFIRMED)
    out["exclusion"] = code(out["exclusion"][0], EXCLUSION)
    out["future_cycles"] = dict(zip(("cycle_length", "follicular_length"), map(number, out["future_cycles"])))
    out["detections"] = [number(x) for x in out["detections"]]
    out["not_confirmed_reasons"] = {
        slot: [text for bit, text in REASON_BITS.items() if int(mask) & bit]
        for slot, mask in zip(REASON_SLOTS, out["not_confirmed_reasons"])}
    if out.pop("risk", None) is not None:
        out["confirmation_transitions"] = dict(zip(
            ("medium_ovulation", "medium_reached_day", "high_ovulation", "high_reached_day"),
            map(number, out["confirmation_transitions"])))
        tags = out["exclusion_tags"]
        out["exclusion_tags"] = [
            {"type": code(tags[i], TAG), "cycle_day": int(tags[i + 1]), "days": int(tags[i + 2])}
            for i in range(0, len(tags), 3)]
    return out


def main():
    p = argparse.ArgumentParser(description="Run a local Popsicle model file on one cycle.")
    p.add_argument("model", type=Path, help="path to your own popsicle_*.pt")
    p.add_argument("--input", type=Path, help="JSON file of inputs (default: a made-up cycle)")
    p.add_argument("--json", action="store_true", help="emit machine-readable JSON")
    args = p.parse_args()
    if not args.model.is_file():
        sys.exit(f"model not found: {args.model}")

    model = load_script(str(args.model), map_location="cpu").eval()
    version = model.version()
    if version not in ("1.6.0", "1.9.1"):
        sys.exit(f"unsupported Popsicle version: {version}")
    cycle = json.loads(args.input.read_text()) if args.input else made_up_cycle()
    with torch.no_grad():
        out = decode(model(**build_inputs(cycle, version)))

    if args.json:
        print(json.dumps({"version": version, **out}))
        return

    print(f"Popsicle {version}, {len(cycle['highest_temperature'])} nights "
          f"({args.input or 'made-up cycle'}); days are cycle days, day 1 = first day of the period")
    for name, value in out.items():
        if name == "detections":
            value = " ".join("-" if v is None else f"{v:.2f}" for v in value)
        elif isinstance(value, dict):
            value = "  ".join(f"{k}={', '.join(v) or 'none' if isinstance(v, list) else v}" for k, v in value.items())
        elif isinstance(value, list):
            value = "; ".join(f"{t['type']} from day {t['cycle_day']} for {t['days']}d" for t in value) or "none"
        print(f"  {name}: {value}")


if __name__ == "__main__":
    main()
