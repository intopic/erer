# Progress

**Phase:** 0. GATE 0 runs in the Actions workflow `gate0`; no passing run yet.

## Done

- Machine and Actions limits checked.
- Current sources read: Agave, Firedancer, protosol, test-vectors,
  solcap-tools, solfuzz-agave (archived), SIMD-0215.
- Existing tools found and probed (D1). Account hash fields found (D2).
  Pins (D3). Scope narrowed by the maintainer (D1). DESIGN.md written.

## Not done

- statesyn code does not exist.

## Next step

Get GATE 0 to pass, then Phase 1 as described in CLAUDE.md.

## Commands

GATE 0 on Ubuntu or WSL 2 (needs git, build-essential, rustup, libudev-dev,
libclang-dev, pkg-config, protobuf-compiler):

    scripts/gate0.sh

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
