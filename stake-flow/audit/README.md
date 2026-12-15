# Stake Flow audit

- Report: [SECURITY_REPORT.md](SECURITY_REPORT.md)
- Proofs of concept: [poc/](poc/) (Rust, [LiteSVM](https://github.com/LiteSVM/litesvm))

## Running the PoCs

Build the audited program from the repository root of `stake-flow`:

```sh
cargo-build-sbf --tools-version v1.52   # produces target/deploy/stake_flow.so
```

PoCs that use only locked staking run on the audited build:

```sh
cd audit/poc
cargo run --bin locked_double_reward     # H-01
cargo run --bin manager_drain            # H-03
cargo run --bin partial_unstake_check    # partial_unstake + reward_debt / rate change
```

`stake_liquid` and `unstake_liquid` always fail on the audited build because of M-01
(stack frame overflow). PoCs that need liquid staking run on a build with the fix from
[m01-box-fix.patch](m01-box-fix.patch). The patch also adds
`anchor-spl/idl-build` to `Cargo.toml`, which `anchor idl build` (`make build`) needs:

```sh
git apply audit/m01-box-fix.patch
cargo-build-sbf --tools-version v1.52
cp target/deploy/stake_flow.so /tmp/stake_flow_patched.so
git apply -R audit/m01-box-fix.patch

cd audit/poc
export STAKE_FLOW_SO=/tmp/stake_flow_patched.so
cargo test -- --include-ignored          # M-01 roundtrip tests
cargo run --bin unfunded_locked_rewards  # H-02
cargo run --bin stake_liquid_bug         # M-02
cargo run --bin unstake_fee_loss         # M-03
cargo run --bin stx_burn_inflation       # M-04
```
