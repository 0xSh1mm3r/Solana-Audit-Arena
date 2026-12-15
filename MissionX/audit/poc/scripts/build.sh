#!/usr/bin/env bash
# Builds the MissionX program and its IDL for the TypeScript PoCs.
#
#   1. target/deploy/missionx_tokens.so via cargo-build-sbf
#   2. IDL JSON + TS type via anchor's own `__anchor_private_print_idl` tests
#
# Why not `anchor build` / `anchor idl build`:
#   - the repo has no Anchor.toml workspace;
#   - anchor-cli 0.30.1 needs rustc < 1.80, and newer anchor-cli versions build
#     the IDL with `--cfg procmacro2_semver_exempt`, which breaks anchor-syn
#     0.30.1 (`Span::source_file` was removed from proc-macro2).
# Running the print tests without that cfg produces the same IDL (only external
# type alias resolution is skipped, which this program does not need).
#
# The audited sources (src/, Cargo.toml, Cargo.lock) are not modified.
set -euo pipefail

POC_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PROGRAM_DIR="$(cd "$POC_DIR/../.." && pwd)"
IDL_DIR="$POC_DIR/idl"
TOOLS_VERSION="${SBF_TOOLS_VERSION:-v1.52}"

cd "$PROGRAM_DIR"

echo ">> cargo-build-sbf (platform-tools $TOOLS_VERSION)"
cargo-build-sbf --tools-version "$TOOLS_VERSION" 2>&1 | grep -E '^(Error|error)|Finished' || true
test -f target/deploy/missionx_tokens.so

echo ">> building IDL"
mkdir -p "$IDL_DIR"
RAW="$(mktemp)"
trap 'rm -f "$RAW" "$RAW.err"' EXIT
ANCHOR_IDL_BUILD_PROGRAM_PATH="$PROGRAM_DIR" \
  cargo test __anchor_private_print_idl --features idl-build -- --show-output --quiet >"$RAW" 2>"$RAW.err" ||
  { cat "$RAW.err" >&2; exit 1; }

node "$POC_DIR/scripts/assemble-idl.mjs" "$RAW" "$IDL_DIR/missionx_tokens.json" "$IDL_DIR/missionx_tokens.ts"
echo ">> done: target/deploy/missionx_tokens.so, audit/poc/idl/"
