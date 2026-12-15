### Stake Flow SECURITY REPORT

## F-00:

**Location:**

**Description:**

**Impact:**

**Recomendations:**

## H-01: `unstake_locked` ignores `reward_debt`, so rewards already taken with `claim_rewards` are paid again from other users' principal

**Location:** `programs/stake-flow/src/lib.rs`
- `claim_rewards`: pays `total_rewards - reward_debt`, then sets `user_stake.reward_debt = total_rewards` (L470-472, L502)
- `unstake_locked`: `rewards = amount * locked_reward_rate_bps * (now - stake_timestamp) / (SECONDS_PER_YEAR * BPS_DENOMINATOR)`, `total_out = amount + rewards` (L372-392)

**Description:**
Locked rewards are computed from `stake_timestamp`, so both instructions see the full reward accrued since the stake was opened. `claim_rewards` handles this with `reward_debt`: it pays only the part not claimed yet and records what it paid. `unstake_locked` does not read `reward_debt`. It pays the full accrued reward again, together with the principal.

Any locked staker can therefore call `claim_rewards` right before `unstake_locked` and receive the rewards twice. The position can then be reopened with `stake_locked` (the PDA is closed and re-created with `init`), so the attack can be repeated.

Rewards are never funded into `stake_vault`: `deposit_yield` sends tokens to `reserve_vault`, and nothing moves them to `stake_vault` unless the liquidity manager calls `rebalance_pools`. Both payouts are taken from `stake_vault`, which holds the principal of all locked and liquid stakers. `config.total_staked` and `config.total_locked` do not change when rewards are paid, so the vault holds less than these liabilities after every payout, and the users who withdraw last cannot withdraw.

**Impact:**
Theft of other users' principal. Each `claim_rewards` + `unstake_locked` pair takes an extra amount equal to the claimed rewards out of the shared vault. Victims (locked or liquid stakers) get `InsufficientVaultBalance` (6015) on withdrawal. The attack needs no privileges, only one locked position held long enough for rewards to accrue. A higher `locked_reward_rate_bps` makes the extra payout larger.

PoC with the default rates (locked 10% APR); Alice and Bob each lock 1000 tokens, one year passes:

| Step | `stake_vault` balance | `total_locked` | `total_rewards_distributed` |
|---|---|---|---|
| Alice and Bob `stake_locked` 1000 each | 2000 | 2000 | 0 |
| Bob `claim_rewards` (gets 100, `reward_debt` = 100) | 1900 | 2000 | 100 |
| Bob `unstake_locked` (gets 1000 + 100 again) | 800 | 1000 | 200 |
| Alice `unstake_locked` (owed 1100) | reverts: `InsufficientVaultBalance` (6015) | | |

Bob received 1200 instead of 1100. Alice cannot withdraw; 200 of her principal was paid to Bob as rewards.

**Proof of concept:** `audit/poc/src/bin/locked_double_reward.rs` (`cargo run --bin locked_double_reward`). It uses only locked staking, so the M-01 stack overflow does not affect it.

```
--- bob unstake_locked (rewards paid again)
stake_vault balance   : 800.000000 (800000000)
config.total_locked   : 1000.000000 (1000000000)
rewards_distributed   : 200.000000 (200000000)
bob received          : 1200.000000 (1200000000)
bob fair payout       : 1100.000000 (1100000000)
bob overpaid          : 100.000000 (100000000)

alice unstake_locked  : FAILED, custom error Some(6015) (InsufficientVaultBalance = 6015)
alice is owed 1100.000000 (1100000000) but the vault holds 800.000000 (800000000)
```

**Recomendations:**
Pay only the unclaimed part in `unstake_locked`:

```diff
-        let total_out = amount
-            .checked_add(rewards)
+        let pending = rewards
+            .checked_sub(user_stake.reward_debt)
+            .ok_or(StakeFlowError::ArithmeticOverflow)?;
+        let total_out = amount
+            .checked_add(pending)
             .ok_or(StakeFlowError::ArithmeticOverflow)?;
```

Use `pending` for `total_rewards_distributed` and in the event as well. Fixing H-01 alone still leaves the rewards themselves unfunded; see H-02.

## H-02: Locked rewards are paid from `stake_vault`, which holds liquid stakers' principal, and are never funded

**Location:** `programs/stake-flow/src/lib.rs`
- `unstake_locked`: pays `amount + rewards` from `stake_vault` (L390-417)
- `claim_rewards`: pays `pending_rewards` from `stake_vault` (L477-499)
- `unstake_liquid`: payout priced from `config.total_staked`, guarded only by `stake_vault.amount >= tokens_out` (L287-303)
- `deposit_yield`: sends tokens to `reserve_vault` (L614-639)

**Description:**
Liquid and locked principal are kept in the same `stake_vault`. Two accounting values describe what the vault owes: `total_staked` (liquid principal, used to price stX) and `total_locked` (locked principal).

Locked rewards are also paid from `stake_vault`, but nothing ever puts reward tokens there:
- `deposit_yield` sends yield to `reserve_vault` and does not change any accounting value.
- The only path from `reserve_vault` to `stake_vault` is a manual `rebalance_pools` by the liquidity manager, which the program never requires or checks.
- When rewards are paid, neither `total_staked` nor `total_locked` is reduced, and no `rewards_funded` budget exists to be reduced.

Every reward payout is therefore taken from user principal. Locked principal is not touched first, because `unstake_locked` pays `amount + rewards` in one transfer. Most of the shortfall lands on liquid stakers: `unstake_liquid` still prices stX from the full `total_staked`, so the last liquid stakers find the vault short.

`liquid_reward_rate_bps` is stored and validated in `initialize` and `update_reward_rates` but never read, and `total_staked` changes only on `stake_liquid` / `unstake_liquid`. The stX price stays at 1:1, so liquid stakers earn nothing and still pay for the locked stakers' rewards.

No malicious action is needed. Honest locked stakers who unstake after the lockup are enough. H-01 makes the loss larger, but this finding exists without it.

**Impact:**
The protocol is insolvent as soon as the first locked reward is paid, unless the liquidity manager manually tops up `stake_vault` with `rebalance_pools`. Liquid stakers lose principal in the amount of all locked rewards paid so far. The users who withdraw last get `InsufficientVaultBalance` (6015). Since stX has a fixed 1:1 price, the loss is not shared pro rata: it falls entirely on whoever redeems last (a bank run).

PoC with the default rates (liquid 5%, locked 10% APR). Alice stakes 1000 liquid, Bob locks 1000, one year passes, the manager deposits 100 tokens of yield:

| Step | `stake_vault` | `reserve_vault` | `total_staked` | `total_locked` |
|---|---|---|---|---|
| Alice `stake_liquid` 1000, Bob `stake_locked` 1000 | 2000 | 0 | 1000 | 1000 |
| 1 year later, manager `deposit_yield` 100 | 2000 | 100 | 1000 | 1000 |
| Bob `unstake_locked` (no `claim_rewards`): 1000 + 100 | 900 | 100 | 1000 | 0 |
| Alice `unstake_liquid` of all her 1000 stX | reverts: `InsufficientVaultBalance` (6015) | | | |

The yield deposited by the manager stays in `reserve_vault`. Alice holds 100% of the stX supply, her 1000 stX still redeem for exactly 1000 after one year (the 5% liquid rate never accrues), and she can recover at most 900 by redeeming part of them.

**Proof of concept:** `audit/poc/src/bin/unfunded_locked_rewards.rs`. `stake_liquid` must work, so run it on a build with the M-01 fix: `STAKE_FLOW_SO=<patched .so> cargo run --bin unfunded_locked_rewards`.

```
--- 1 year later: manager deposit_yield 100
stake_vault balance   : 2000.000000 (2000000000)
reserve_vault balance : 100.000000 (100000000)
config.total_staked   : 1000.000000 (1000000000)
config.total_locked   : 1000.000000 (1000000000)
alice stX 1000.000000 (1000000000) would redeem for 1000.000000 (1000000000) (5% liquid APR never accrues)
--- bob unstake_locked: 1000 principal + 100 rewards from stake_vault
stake_vault balance   : 900.000000 (900000000)
reserve_vault balance : 100.000000 (100000000)
config.total_staked   : 1000.000000 (1000000000)
config.total_locked   : 0.000000 (0)
bob received          : 1100.000000 (1100000000)

alice unstake_liquid  : FAILED, custom error Some(6015) (InsufficientVaultBalance = 6015)
```

**Recomendations:**
Separate principal from rewards:
- Pay locked rewards from `reserve_vault` (or a dedicated reward vault) and never from `stake_vault`. If the reward vault is short, pay what is available and keep the rest as `reward_debt` instead of touching principal.
- Track the reward budget explicitly (e.g. `rewards_available`, increased by `deposit_yield` and decreased by every payout), and require `pending <= rewards_available`.
- Keep the invariant `stake_vault.amount >= total_staked + total_locked` and check it at the end of every instruction that moves tokens out of `stake_vault`.
- Either implement liquid rewards (for example, add liquid yield to `total_staked` in `deposit_yield` so the stX price grows) or remove `liquid_reward_rate_bps` and document that liquid staking earns nothing.

## H-03: The liquidity manager can move all user principal to its own account with `rebalance_pools` + `withdraw_reserves`

**Location:** `programs/stake-flow/src/lib.rs`
- `rebalance_pools`: moves any `amount <= stake_vault.amount` from `stake_vault` to `reserve_vault` (L641-712)
- `withdraw_reserves`: sends any `amount <= reserve_vault.amount` to `manager_token_account` (L578-611)
- `LiquidityManagerAction`: `manager_token_account` only needs `token::authority = liquidity_manager` (L1236-1267)

**Description:**
The protocol describes the liquidity manager as a separate, limited role: "withdraws reserves for yield farming, deposits yield back". Each instruction looks limited when read on its own: `withdraw_reserves` touches only `reserve_vault`, and `rebalance_pools` only moves tokens between the two protocol vaults.

Combined, they give the manager full control of user principal:
1. `rebalance_pools(stake_vault.amount, from_stake_to_reserve = true)` moves all staked tokens to `reserve_vault`. There is no check against `total_staked + total_locked`.
2. `withdraw_reserves(reserve_vault.amount)` sends them to a token account owned by the manager.

Neither instruction has a cap, a rate limit, a timelock, a second signer, or an `is_paused` check. `deposit_yield` is never required, and no accounting value records how much the manager holds outside the protocol. Pausing the protocol does not stop the manager, and it also blocks users from exiting while the manager can still withdraw.

**Impact:**
Loss of all user funds (liquid and locked principal and the reserve) if the liquidity manager key is compromised or the manager acts maliciously. The admin cannot stop this in time: `pause_protocol` does not apply to manager instructions, and both steps fit in one transaction. If the manager is meant to be a fully trusted role equal to the admin, this is a centralization risk; with the role described in the code ("yield farming" on reserves), the manager can take much more than the reserve.

PoC: Alice and Bob each lock 1000 tokens; the admin sets a separate liquidity manager:

| Step | `stake_vault` | `reserve_vault` | manager's account | `total_locked` |
|---|---|---|---|---|
| Alice and Bob `stake_locked` 1000 each | 2000 | 0 | 0 | 2000 |
| Manager `rebalance_pools(2000, stake → reserve)` | 0 | 2000 | 0 | 2000 |
| Manager `withdraw_reserves(2000)` | 0 | 0 | 2000 | 2000 |
| Alice `unstake_locked` after the lockup | reverts: `InsufficientVaultBalance` (6015) | | | |

**Proof of concept:** `audit/poc/src/bin/manager_drain.rs` (`cargo run --bin manager_drain`). Only locked staking is used, so M-01 does not affect it.

```
--- manager rebalance_pools(all of stake_vault, stake -> reserve)
stake_vault balance   : 0.000000 (0)
reserve_vault balance : 2000.000000 (2000000000)
manager token X ATA   : 0.000000 (0)
--- manager withdraw_reserves(all)
stake_vault balance   : 0.000000 (0)
reserve_vault balance : 0.000000 (0)
manager token X ATA   : 2000.000000 (2000000000)
config.total_locked   : 2000.000000 (2000000000)

alice unstake_locked after lockup: FAILED, custom error Some(6015) (InsufficientVaultBalance = 6015)
```

**Recomendations:**
- In `rebalance_pools`, never move principal: when moving from stake to reserve, require `stake_vault.amount - amount >= total_staked + total_locked`.
- Track funds deployed outside the protocol (e.g. `reserves_deployed`, increased by `withdraw_reserves` and decreased by `deposit_yield`) and cap it, for example as a share of the reserve.
- Restrict the destination of `withdraw_reserves` to an allow-listed strategy account set by the admin, not any account of the manager.
- Put large manager withdrawals behind a timelock or a multisig, and make manager instructions respect `is_paused` so that the admin can stop them.

## M-01: `StakeLiquid` / `UnstakeLiquid` account validation overflows the 4 KiB stack frame, making liquid staking unusable

**Location:** `programs/stake-flow/src/lib.rs`
- `StakeLiquid` accounts struct (L1012), used by `stake_liquid` (L150)
- `UnstakeLiquid` accounts struct (L1107), used by `unstake_liquid` (L279)

**Description:**
Anchor deserializes every account of an instruction on the stack inside the generated `try_accounts`. Both structs hold several `InterfaceAccount<Mint>` / `InterfaceAccount<TokenAccount>` values by value, so the frame of `try_accounts` grows to 4160 bytes. The SBF VM allows only 4096 bytes per stack frame. `cargo-build-sbf` reports this but still produces the `.so`:

```
Error: Function <stake_flow::StakeLiquid as Accounts>::try_accounts
Stack offset of 4104 exceeded max offset of 4096 by 8 bytes, please minimize large stack variables.
Estimated function frame size: 4160 bytes.
Exceeding the maximum stack offset may cause undefined behavior during execution.
```

The same error is reported for `UnstakeLiquid::try_accounts` once `StakeLiquid` is fixed (the compiler reports one function at a time). The deployed `target/deploy/stake_flow.so` is byte-identical to a fresh build of the audited source, so it contains this bug.

At runtime the out-of-frame writes corrupt adjacent stack memory, including the `AccountInfo` of `token_program`. The first CPI into the token program (`transfer_checked` in `stake_liquid`) then fails with:

```
Program B2jG5ZT7ySJmqpiWx3Jpszsy3LKtsLy9dxS8jvgjaBuq invoke [1]
Instruction: StakeLiquid
TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA's writable privilege escalated
Program B2jG5ZT7ySJmqpiWx3Jpszsy3LKtsLy9dxS8jvgjaBuq failed: Cross-program invocation with unauthorized signer or writable account
```

This happens on every call, with valid accounts, for both SPL Token and Token-2022 mints.

**Impact:**
Liquid staking is fully unavailable: no user can call `stake_liquid`, so no stX is ever minted, and `unstake_liquid` cannot be executed either. This breaks one of the two core features of the protocol. No funds are at risk, because tokens never enter the vault through this path. The behavior is undefined, so a different build (other toolchain or dependency versions) may corrupt other values instead of failing cleanly.

**Proof of concept:** `audit/poc/src/lib.rs`, tests `stake_and_unstake_liquid_roundtrip` and `stake_liquid_twice_reuses_stx_ata`. They fail on the audited build and pass on a build with the fix below (`STAKE_FLOW_SO=<patched .so> cargo test -- --include-ignored`).

**Recomendations:**
Move large accounts to the heap with `Box`. Boxing `stx_mint` in both structs is enough to bring the frames under the limit:

```diff
 pub struct StakeLiquid<'info> {
     ...
-    pub stx_mint: InterfaceAccount<'info, Mint>,
+    pub stx_mint: Box<InterfaceAccount<'info, Mint>>,
     ...
 }

 pub struct UnstakeLiquid<'info> {
     ...
-    pub stx_mint: InterfaceAccount<'info, Mint>,
+    pub stx_mint: Box<InterfaceAccount<'info, Mint>>,
     ...
 }
```

Treat the `Stack offset ... exceeded` message from `cargo-build-sbf` as a build failure in CI, so that such builds are never deployed.

## M-02: Staking accounts the sent amount instead of the received amount, so Token-2022 transfer fees create bad debt in the stake vault

**Location:** `programs/stake-flow/src/lib.rs`
- `stake_liquid`: `config.total_staked += amount` (L209-212); stX is minted from `amount` (L160-170)
- `stake_locked`: `user_stake.amount = amount` (L251), `config.total_locked += amount` (L264-267)
- `unstake_liquid`: payout `tokens_out = stx_amount * total_staked / stx_supply`, guarded by `stake_vault.amount >= tokens_out` (L301)

**Description:**
`initialize` takes `token_program: Interface<'info, TokenInterface>` and accepts any `stake_token_mint`, so token X can be a Token-2022 mint with the `TransferFeeConfig` extension. Such a mint withholds a fee on every transfer: when a user stakes `amount`, the vault receives only `amount - fee`.

The program never checks how much actually arrived. `stake_liquid` adds the full `amount` to `total_staked` and mints stX for the full `amount`; `stake_locked` records the full `amount` in `user_stake.amount` and `total_locked`. From the first deposit on, the recorded liabilities are larger than the tokens in the vault, and every new deposit grows the gap.

`unstake_liquid` prices stX from `total_staked`, not from the vault balance. Early redeemers are paid their full recorded share out of the real balance, which also holds other users' deposits (including locked positions, since both modes share `stake_vault`). The shortfall is pushed onto whoever withdraws last.

A transfer fee does not have to exist at `initialize`: if the mint's fee config authority sets one later (`set_transfer_fee`), it applies from 2 epochs later without any action from the protocol.

**Impact:**
The protocol becomes insolvent in proportion to the fee. Users who withdraw first take funds belonging to others; the last users cannot withdraw. `unstake_liquid` reverts with `InsufficientVaultBalance` for them, and their tokens stay locked until someone donates or deposits the difference.

PoC run with a 10% fee, two users staking 100 tokens each:

| Step | `config.total_staked` | `stake_vault` balance | stX supply |
|---|---|---|---|
| Alice stakes 100 | 100 | 90 | 100 |
| Bob stakes 100 | 200 | 180 | 200 |
| Alice unstakes all 100 stX (paid 100 from the vault) | 100 | 80 | 100 |
| Bob unstakes all 100 stX | reverts: `InsufficientVaultBalance` (6015) | | |

Bob owns 100% of the stX supply but can only get 80 tokens out by redeeming part of his stX; the remaining 20 of his principal paid Alice's fees.

**Proof of concept:** `audit/poc/src/bin/stake_liquid_bug.rs` (`cargo run --bin stake_liquid_bug`). The mint is created with `setup_with_transfer_fee(1_000, u64::MAX)` (10%, no cap). After one `stake_liquid` of 100 tokens:

```
--- after stake_liquid
alice token X ATA     : 900.000000 (900000000)
alice stX ATA         : 100.000000 (100000000)
config.total_staked   : 100.000000 (100000000)
stake_vault balance   : 90.000000 (90000000)
stX minted (supply)   : 100.000000 (100000000)
```

**Recomendations:**
Account for what the vault actually received. Read the vault balance before and after the transfer, and use the difference for `total_staked`, `total_locked`, `user_stake.amount` and the stX mint amount:

```rust
let before = ctx.accounts.stake_vault.amount;
token_interface::transfer_checked(/* ... */, amount, decimals)?;
ctx.accounts.stake_vault.reload()?;
let received = ctx.accounts.stake_vault.amount
    .checked_sub(before)
    .ok_or(StakeFlowError::ArithmeticOverflow)?;
// use `received` instead of `amount` from here on
```

If fee-on-transfer tokens are not meant to be supported, reject them instead: in `initialize`, refuse a `stake_token_mint` that has the `TransferFeeConfig` extension (or any extension outside an allow-list). This also covers a fee that the fee authority enables after deployment.

## M-03: Payouts ignore the Token-2022 transfer fee and have no minimum-output check, so users receive less than the program reports

**Location:** `programs/stake-flow/src/lib.rs`, every `transfer_checked` out of a protocol vault:

| Instruction | Transfer | Amount sent |
|---|---|---|
| `unstake_liquid` (L279) | `stake_vault` → user (L326) | `tokens_out` |
| `unstake_locked` (L355) | `stake_vault` → user (L408) | `total_out` |
| `claim_rewards` (L442) | `stake_vault` → user (L490) | `pending_rewards` |
| `instant_unlock` (L745) | `stake_vault` → user (L768) | `amount` |
| `partial_unstake` (L801) | `stake_vault` → user (L872) | `total_out` |
| `withdraw_reserves` (L578) | `reserve_vault` → manager (L594) | `amount` |
| `rebalance_pools` (L641) | `stake_vault` ↔ `reserve_vault` (L669, L689) | `amount` |

**Description:**
When token X is a Token-2022 mint with `TransferFeeConfig` (see M-02), the fee is also withheld on every transfer out of the vaults. The program computes a payout, for example `tokens_out` in `unstake_liquid`, sends exactly that amount, and emits it in the event (`LiquidUnstaked.tokens_returned`, `LockedUnstaked`, `RewardsClaimed`, ...). The user's account receives only `payout - fee`. Neither the instructions nor the events account for this difference.

None of these instructions take a minimum-output argument. A user calling `unstake_liquid(stx_amount)` cannot bound what reaches their wallet. The mint's fee config authority is an external party, not the protocol. It can raise the fee up to 100% (`set_transfer_fee`, capped only by `maximum_fee`), and the new fee applies 2 epochs later. Transactions sent after that point succeed and deliver almost nothing.

`rebalance_pools` moves tokens between the protocol's own vaults, and each move loses the fee as well. The manager sends `amount` and the destination vault receives `amount - fee`. The lost amount is not reflected in `total_staked` / `total_locked`, so every rebalance widens the shortfall described in M-02.

**Impact:**
- Users receive less than the amount computed and logged by the program. With M-02 in place, the users who withdraw last also absorb the deposit fees of everyone else. In the M-02 scenario with a 10% fee, Bob stakes 100 tokens. Only 80 remain in the vault for him, and after the outgoing fee he can receive at most `80 - 8 = 72`. He loses 28 of 100: his own deposit fee (10), Alice's deposit fee (10) and the withdrawal fee (8). His remaining 20 stX are backed by an empty vault.
- A fee increase by the mint's fee authority goes straight through to users, with no way for them to revert on a bad outcome.
- Repeated rebalancing makes the protocol steadily more insolvent, and no one sees it in the protocol's own counters.

**Proof of concept:** `audit/poc/src/bin/unstake_fee_loss.rs` (`cargo run --bin unstake_fee_loss`). Token X has a 10% transfer fee; Alice and Bob each stake 100, Alice redeems first, then Bob:

```
>>> alice unstake_liquid(100.000000 (100000000))
program sends (tokens_out) : 100.000000 (100000000)
transfer fee withheld      : 10.000000 (10000000)
alice received             : 90.000000 (90000000)

>>> bob unstake_liquid(100.000000 (100000000))
reverted: InstructionError(0, Custom(6015))

>>> bob unstake_liquid(80.000000 (80000000))
program sends (tokens_out) : 80.000000 (80000000)
transfer fee withheld      : 8.000000 (8000000)
bob received               : 72.000000 (72000000)

--- after bob unstakes the maximum
config.total_staked   : 20.000000 (20000000)
stake_vault balance   : 0.000000 (0)
stX minted (supply)   : 20.000000 (20000000)

=== bob: staked 100.000000 (100000000), received 72.000000 (72000000), lost 28.000000 (28000000), stX left 20.000000 (20000000)
```

The `rebalance_pools` part is based on code review and is not covered by this PoC.

**Recomendations:**
- Add a `min_amount_out` argument to every user payout instruction (`unstake_liquid`, `unstake_locked`, `claim_rewards`, `instant_unlock`, `partial_unstake`). Compare it with the amount the user actually receives, after the fee: use `TransferFeeConfig::calculate_epoch_fee` on the mint, or check the user's balance before and after the transfer.
- Emit both the gross amount sent and the net amount received, so that indexers and UIs show correct numbers.
- In `rebalance_pools`, account for the amount actually received by the destination vault, or forbid fee-bearing mints as recommended in M-02. Rejecting `TransferFeeConfig` mints in `initialize` removes this whole class of issues.

## M-04: The first liquid staker can inflate the stX price by burning stX outside the program and steal from the next depositor

**Location:** `programs/stake-flow/src/lib.rs`
- `stake_liquid`: `stx_to_mint = amount * stx_supply / total_staked`, rounded down (L160-173)
- `unstake_liquid`: `tokens_out = stx_amount * total_staked / stx_supply`, rounded down (L287-297)

**Description:**
The stX price is `total_staked / stx_mint.supply`. `total_staked` changes only inside stake_flow, but the supply does not: any stX holder can call `Burn` on the token program directly for their own stX. This lowers the supply without changing `total_staked`, so the value of every remaining stX unit goes up.

When the pool is empty, an attacker can:
1. `stake_liquid(A)`: receives `A` stX (1:1).
2. Burn `A - 1` base units of stX directly. Now `stx_supply = 1` and `total_staked = A`, so one base unit of stX is worth `A` tokens.
3. Front-run the victim's `stake_liquid(V)`. The victim receives `floor(V / A)` base units of stX; everything below the next multiple of `A` is lost to rounding and stays in the pool.
4. `unstake_liquid(1)`: redeem the single unit for its share of the pool, which now includes the rounded-off part of the victim's deposit.

`require!(stx_to_mint > 0)` only rejects deposits smaller than `A`. Deposits between `A` and `2A` lose up to half of their value. Neither `stake_liquid` nor `unstake_liquid` takes a minimum-output parameter, so the victim cannot protect itself. A front-run on Solana is possible through ordering by the leader or a Jito bundle.

The burned stX does not cost the attacker anything: the tokens behind it stay in `total_staked` and are redeemed by the attacker's remaining unit.

**Impact:**
Loss of up to ~50% of a victim's deposit while the liquid pool is empty or small (right after launch, or after all liquid stakers have exited). The attacker needs only the first deposit. Once the supply is large and held by many users the attack no longer works, because the attacker can burn only its own stX.

PoC: the attacker stakes 1000 tokens, burns all but one base unit of stX, the victim stakes 1999 tokens:

| Step | `total_staked` | stX supply (base units) |
|---|---|---|
| Attacker `stake_liquid` 1000 | 1000 | 1 000 000 000 |
| Attacker burns 999 999 999 stX through the token program | 1000 | 1 |
| Victim `stake_liquid` 1999, gets 1 base unit of stX | 2999 | 2 |
| Attacker `unstake_liquid(1)`, gets 1499.5 | 1499.5 | 1 |
| Victim `unstake_liquid(1)`, gets 1499.5 | 0 | 0 |

The attacker gains 499.5 tokens and the victim loses 499.5 tokens.

**Proof of concept:** `audit/poc/src/bin/stx_burn_inflation.rs`. `stake_liquid` must work, so run it on a build with the M-01 fix: `STAKE_FLOW_SO=<patched .so> cargo run --bin stx_burn_inflation`.

```
--- attacker burns stX outside the program (supply = 1)
config.total_staked   : 1000.000000 (1000000000)
stX supply            : 1 base units
--- victim stake_liquid 1999
config.total_staked   : 2999.000000 (2999000000)
stX supply            : 2 base units
victim stX            : 1 base unit(s)
...
attacker profit       : 499.500000 (499500000)
victim deposited      : 1999.000000 (1999000000)
victim withdrew       : 1499.500000 (1499500000)
victim loss           : 499.500000 (499500000)
```

**Recomendations:**
- Use virtual shares and assets in the price formula, for example `stx_to_mint = amount * (stx_supply + VIRTUAL_SHARES) / (total_staked + VIRTUAL_ASSETS)` and the inverse in `unstake_liquid`. This keeps the price of one stX unit close to 1 regardless of burns. Alternatively, mint a non-redeemable initial stX amount to the protocol in `initialize` (dead shares) so that the supply can never drop close to zero.
- Add slippage parameters `min_stx_out` to `stake_liquid` and `min_tokens_out` to `unstake_liquid`, and revert when the result is lower.

## I-01: Anyone can initialize the protocol before the intended admin

**Location:** `programs/stake-flow/src/lib.rs`
- `initialize` (L72), `config.admin = ctx.accounts.admin.key()` (L92)
- `Initialize` accounts struct (L927), `admin: Signer` (L975)

**Description:**
`initialize` has no access control: whoever calls it first becomes `admin`, and also `operator` and `liquidity_manager`, which default to the admin (L92-94). The caller also chooses `stake_token_mint` and both reward rates. Nothing ties the caller to the deployer, for example to the program's upgrade authority or a hard-coded admin key.

`protocol_config` is a PDA with fixed seeds (`[b"protocol_config"]`), so it can be created only once. There is also no instruction to change `admin`. If an attacker initializes between the program deployment and the team's `initialize` transaction, the team's call fails and the attacker keeps the admin role for good.

**Impact:**
The intended admin has to notice the takeover and redeploy under a new program ID. If they don't, the protocol runs with a hostile admin and liquidity manager. That party picks the staked token and can call `withdraw_reserves`, `rebalance_pools`, `pause_protocol` and `update_reward_rates`. The attack needs a race with the deployment, so it is prevented in practice by deploying and initializing in one step. That is why this finding is informational.

**Recomendations:**
Restrict `initialize` to a known key. Either check that `admin` is the program's upgrade authority, by passing the `ProgramData` account and comparing its `upgrade_authority_address`, or compare `admin` to a constant admin pubkey. As an operational mitigation, deploy and initialize in the same script and check the resulting `ProtocolConfig.admin`.

## I-02: `stx_mint` sets a freeze authority that the program never uses

**Location:** `programs/stake-flow/src/lib.rs`
- `Initialize` accounts struct, `stx_mint`: `mint::freeze_authority = protocol_config` (L948)

**Description:**
`initialize` creates the stX mint with `protocol_config` as its freeze authority, but no instruction calls `freeze_account` or `thaw_account`. Only the program can sign for this PDA, so the authority has no use in the current code.

**Impact:**
Nothing can be frozen today. However, the authority remains set on-chain. Wallets, DEXes and lending markets often treat a mint with a freeze authority as riskier, which can limit where stX is accepted. A future program upgrade could also add freezing of user stX balances, and holders cannot see this from the mint alone.

**Recomendations:**
If freezing is not part of the design, remove `mint::freeze_authority`, so that the stX mint is created without a freeze authority. If freezing is planned, add explicit, documented admin-only `freeze`/`thaw` instructions, so that the power is visible in the program interface.

## I-03: Unused `rent` sysvar account in `initialize`

**Location:** `programs/stake-flow/src/lib.rs`
- `Initialize` accounts struct, `pub rent: Sysvar<'info, Rent>` (L979)

**Description:**
`Initialize` requires the `Rent` sysvar account, but neither the instruction handler nor the generated `init` code uses it. Anchor 0.32 computes rent through the `Rent::get()` syscall, and `create_account`/`InitializeMint2`/`InitializeAccount3` do not need the sysvar either.

**Impact:**
No security impact. Every `initialize` transaction carries one more account (32 bytes plus deserialization and a sysvar address check), and clients must supply an account that has no purpose.

**Recomendations:**
Remove `rent` from the `Initialize` struct.

## I-04: `stake_token_mint` is not checked against the vaults' mint or `protocol_config.stake_token_mint`

**Location:** `programs/stake-flow/src/lib.rs`, accounts structs that take `stake_token_mint` together with a protocol vault:

| Struct | `stake_token_mint` | Vault without a mint check |
|---|---|---|
| `StakeLiquid` | L1029 | `stake_vault` (L1037) |
| `StakeLocked` | L1070 | `stake_vault` (L1078) |
| `UnstakeLiquid` | L1123 | `stake_vault` (L1131) |
| `UnstakeLocked` | L1162 | `stake_vault` (L1170) |
| `ClaimRewards` | L1204 | `stake_vault` (L1212) |
| `InstantUnlock` | L1320 | `stake_vault` (L1328) |
| `PartialUnstake` | L1363 | `stake_vault` (L1371) |
| `RebalancePools` | L1404 | `stake_vault` (L1412), `reserve_vault` (L1420) |
| `LiquidityManagerAction` | L1246 | `reserve_vault` (L1254) |

**Description:**
`stake_token_mint` is an unconstrained `InterfaceAccount<Mint>` in every instruction above. The vaults are validated by seeds and by key (`stake_vault.key() == protocol_config.stake_vault`), but not by mint: there is no `token::mint = stake_token_mint` on the vault and no `stake_token_mint.key() == protocol_config.stake_token_mint` constraint. The user's or manager's token account is checked only against the passed mint (`token::mint = stake_token_mint`). As a result, the account validation as a whole accepts any mint the caller supplies, together with a matching token account.

The vault itself always has the correct mint: it is a fixed PDA created in `initialize` with `token::mint = stake_token_mint`. Today a substituted mint is rejected only later, inside the token program, because `transfer_checked` requires the mint to match both the source and the destination account. The program also reads `stake_token_mint.decimals` before that CPI and passes it on.

**Impact:**
No direct impact in the current code: every path that uses the mint ends in `transfer_checked` against a protocol vault, which reverts on a mismatch. The protection relies on the token program, not on the program's own validation. Any future change that uses `stake_token_mint` or the user's token account without such a CPI would accept a fake token as token X. Examples are crediting from a balance, a plain `transfer` instead of `transfer_checked`, or minting stX before the transfer. Failing early with a clear `InvalidMint` error is also easier to debug than a token program error.

**Recomendations:**
Bind the mint to the protocol in every listed struct, for example:

```rust
#[account(
    address = protocol_config.stake_token_mint @ StakeFlowError::InvalidMint,
)]
pub stake_token_mint: InterfaceAccount<'info, Mint>,
```

Alternatively, add `token::mint = stake_token_mint` to `stake_vault` / `reserve_vault`. Consider also checking `token_program.key() == *stake_token_mint.to_account_info().owner`, so that the token program matches the mint's owner.

