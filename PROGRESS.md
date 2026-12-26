# Progress

**Phase:** 0, stopped at step 3. Waiting for the maintainer's choice on D1 in
DECISIONS.md.

## Done

- Machine and Actions limits checked.
- Current sources read: Agave, Firedancer, protosol, test-vectors,
  solcap-tools, solfuzz-agave (archived), SIMD-0215.
- Existing tools found and probed (D1). Account hash fields found (D2).
  Candidate pins (D3).

## Not done

- Neither client has been built or run. GATE 0 has not been attempted.
- DESIGN.md, workflows and statesyn code do not exist.

## Next step

Get the scope decision for D1, write it in DECISIONS.md, then write DESIGN.md
and a workflow for GATE 0.

## Commands

Probe of existing tools (needs Python 3 and Rust):

    git clone https://github.com/firedancer-io/solcap-tools
    git -C solcap-tools checkout 44dc8e2a5c65435daf57b009c108234f316224f7
    cargo build --manifest-path solcap-tools/Cargo.toml
    python3 scripts/probe_existing_tools.py solcap-tools/target/debug/solcap-tools /tmp/statesyn-probe

The probe deletes and recreates its output directory (the second argument).

## Limits

- Development machine: 2 cores, 8 GB RAM, about 20 GB free disk, WSL 2 enabled
  but no distribution installed. Neither client will be built there.
- Actions, public repository, standard Linux runner: 4 cores, 16 GB RAM, 14 GB
  disk, 6 hours per job, 20 jobs at once, 10 GB cache, 500 MB artifacts (GitHub
  Free, plan ASSUMED).
- Public fixtures at the pinned commit: 72,488 in `stable/`, of which 570 are
  blocks and 7,594 are transactions.

## Open problems

- Disk may be tight for an Agave release build on a 14 GB runner. ESTIMATED,
  not tried.
