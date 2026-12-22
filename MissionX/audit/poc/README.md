# MissionX — security review

- [`SECURITY_REPORT.md`](../SECURITY_REPORT.md): findings
- this folder: TypeScript proofs of concept running against the compiled program in [LiteSVM](https://github.com/LiteSVM/litesvm)

## Running the PoCs

Requirements: Solana CLI 2.x (`cargo-build-sbf` with platform-tools v1.52), Rust stable, Node 20+.

```bash
cd MissionX/audit/poc
npm install
npm run build   # builds target/deploy/missionx_tokens.so and idl/
npm test        # runs every PoC in tests/
```

Run a single PoC with `npx tsx --test tests/<file>.test.ts`.

`scripts/build.sh` explains why the IDL is built from anchor's print tests instead of `anchor idl build`. The audited sources are not modified.

## Layout

```
poc/
  helpers/svm.ts       generic LiteSVM helpers (send, expect failure, time travel, balances)
  helpers/missionx.ts  PDAs, account decoding, protocol flows (setup, create, open, accept, buy, sell)
  idl/                 generated IDL + TS type
  scripts/             build scripts
  tests/               one file per finding; 00-smoke.test.ts checks the harness itself
```
