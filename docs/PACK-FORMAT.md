# Collective learning format (paceline-stats/1, paceline-pack/1)

Language-neutral JSON, shared by Paceline (Rust, src/pack.rs) and auto-fan-curve (C#). The Rust code is the reference implementation; its tests are the conformance cases.

## Stats record (leaves the machine only with `collective.upload` on)

One JSON object per line (JSONL). Unknown fields are refused.

| Field | Type | Rule |
|---|---|---|
| format | string | `paceline-stats/1` |
| producer | string | `paceline` or `auto-fan-curve` |
| install_id | string | 16-64 hex chars, random per install, no user data |
| day | string | `YYYY-MM-DD` |
| hw_class | string | Paceline: topology class (`hybrid-6p8e-20t`, `uniform-8c16t`); fan app: laptop model |
| app | string | lowercase exe name only if on the public allowlist (`pack::PUBLIC_APPS`), else `other` (never aggregated) |
| context | string | `ac` or `battery` (fan app may add a load bucket, e.g. `ac\|load-high`) |
| arm | string | `dimension=value`, e.g. `cpu_set=PCORE`, `curve=quiet` |
| trials | integer | >= 1 |
| median_reward_delta | number | (baseline - arm) / baseline of the metric, positive = better, -1..1 |
| app_major | integer | app major version, 0 if unknown |

Never sent: other process names, window titles, paths, user names, raw timelines, frame-time traces.

## Priors pack (comes down, signed)

`priors.pack.json` plus `priors.pack.json.sig` (hex ed25519 signature over the exact file bytes, same key as releases).

```
{ "format": "paceline-pack/1", "seq": 3, "created": "2026-12-20",
  "priors": [ { "producer": "paceline", "hw_class": "hybrid-6p8e-20t", "app": "cs2.exe", "context": "ac",
                "arm": "cpu_set=PCORE", "median_reward_delta": 0.05, "installs": 4, "trials": 22 } ] }
```

Verification (refused on any failure): signature against the pinned public key, format, `seq` strictly above the last accepted one (no replay), every prior with installs >= 3 and |delta| <= 1. No public key configured = packs refused.

## Aggregation (`paceline aggregate <stats.jsonl> <seq> <out>`)

1. Drop invalid records (format, producer, id, range, day, arm).
2. One record per install per (producer, hw_class, app, context, arm): the latest day.
3. Groups with fewer than 3 installs: no prior.
4. Reject records farther than 3 x MAD from the group median; a poisoned upload does not move the median.
5. Prior = median of the rest (still >= 3 installs). The owner reviews the pack diff, then `paceline sign-file <key> <pack>`.

## How a prior is used

A prior adds 2 pseudo-trials (win if delta > 0, loss otherwise) to an arm that already exists on the machine. It reorders the first trials, never adds an arm and never widens the safety envelope; local trials outweigh it after a few rounds.

## Upload interface

`pack::Uploader::upload(invite_token, records)`, at most once per install per day (`pack::may_upload`). No backend exists yet (`NoBackend` returns an error, logged as an event). A backend needs: invite token per person, store records, run the aggregation above, publish a signed pack.

## What auto-fan-curve would need (not changed in this run)

1. Writer: emit `paceline-stats/1` records with `producer: "auto-fan-curve"`, `app: "fan-curve"`, `hw_class` = laptop model, `arm` = `curve=<profile>`, `median_reward_delta` from its own metric (e.g. noise or temperature score vs its baseline curve).
2. Verifier: ed25519 detached signature check over the pack bytes (.NET has no built-in Ed25519: NSec or BouncyCastle), the same seq and installs rules, and the pinned public key.
3. Reader: filter priors by `producer == "auto-fan-curve"`; apply them only as an order of first trials.
4. Same allowlist and never-sent list as above.
