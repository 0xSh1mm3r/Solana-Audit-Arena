# MissionX SECURITY REPORT

## I-01: `init` can be invoked by any user

## I-02: PDA bumps are not stored, so every instruction re-derives them with `find_program_address`

**Location:**
- `src/state/global_config.rs`, `src/state/missionx.rs`, `src/state/moderator.rs`: no `bump` field in `Configuration`, `Missionx` or `ModeratorState`
- Every `#[derive(Accounts)]` struct in `src/instructions/` uses a bare `bump` for its PDAs:
  - `config` (`[CONFIG_PDA_SEED]`): all instructions
  - `missionx_state` (`[MISSIONX_STATE, mint]`)
  - `token_vault_pda` (`[MISSIONX_TOKEN_VAULT, mint, missionx_state]`)
  - `moderator_config` (`[MISSIONX_MODERATOR, moderator]`)

**Description:**
For `seeds = [...], bump` with no value, Anchor generates the following in `try_accounts`:

```rust
let (pda, bump) = Pubkey::find_program_address(&[CONFIG_PDA_SEED], program_id);
__bumps.config = bump;
if config.key() != pda {
    return Err(ErrorCode::ConstraintSeeds.into());
}
```

`find_program_address` tries bumps from 255 down and calls `create_program_address` (1500 CU per attempt) until it finds an address off the curve. The program never stores the bump it found at `init`, so this search runs again for every PDA in every instruction. An instruction such as `complete_missionx` or `migrate` derives three or four PDAs on each call.

This is not a security issue. The search always returns the canonical bump, and `key() != pda` rejects any other address. A PDA built from the same seeds with a non-canonical bump is a different pubkey, so it fails with `ConstraintSeeds` (2006), or with `AccountNotInitialized` (3012) if no account exists there. `init` / `init_if_needed` use the same canonical derivation, so only one `Configuration`, one `Missionx` per mint and one `ModeratorState` per moderator can ever exist.

**Impact:**
Extra compute on every call: at least 1500 CU per PDA, more for seeds whose canonical bump is below 255. This leaves less room in the compute budget and raises priority fees for users. Funds and access control are not affected.

**Recommendations:**
Store the canonical bump when the account is created, and pass it to the constraint so Anchor calls `create_program_address` once instead of searching:

```diff
 #[account]
 pub struct Configuration {
     ...
+    pub bump: u8,
 }

 // init.rs
+    config.bump = ctx.bumps.config;

 // every other instruction
     #[account(
         seeds = [CONFIG_PDA_SEED],
-        bump
+        bump = config.bump
     )]
     pub config: Box<Account<'info, Configuration>>,
```

Do the same for `Missionx` (`missionx_state`, and its bump also goes into the vault's signer seeds), `ModeratorState` and `token_vault_pda`. The vault is a token account, so its bump has to be stored in `Missionx`. Adding a field changes the account layout and size (`space = 8 + size_of::<...>()`). Already deployed accounts would need a migration or `realloc`, so this is easiest to do before launch.

## M-01: `ConfirmAccounts` / `MigrateAccounts` account validation overflows the 4 KiB stack frame

**Status:** found at build time. Runtime impact not yet confirmed by a PoC.

**Location:**
- `src/instructions/complete.rs`: `ConfirmAccounts` (L11), used by `complete_missionx` (`src/lib.rs` L118)
- `src/instructions/migrate.rs`: `MigrateAccounts` (L16), used by `migrate` (`src/lib.rs` L141)

**Description:**
Anchor deserializes every account of an instruction on the stack inside the generated `try_accounts`. `config` and `missionx_state` are already boxed, but both structs still hold several `InterfaceAccount<Mint>` / `InterfaceAccount<TokenAccount>` values by value. `ConfirmAccounts` also holds `Option<Account<ModeratorState>>` by value:

| Struct | Unboxed accounts | Estimated frame | Over the 4096-byte limit by |
|---|---|---|---|
| `ConfirmAccounts` | `token_mint`, `token_vault_pda`, `creator_ata`, `player_ata`, `moderator_config` | 4352 bytes | 8 bytes |
| `MigrateAccounts` | `token_mint`, `token_vault_pda`, `executor_ata`, `creator_ata`, `player_ata`, `fee_recipient_ata` | 5568 bytes | 1160 bytes |

`cargo-build-sbf` (platform-tools v1.52) reports this but still produces the `.so`:

```
Error: Function <missionx_tokens::instructions::complete::ConfirmAccounts as Accounts>::try_accounts
Stack offset of 4104 exceeded max offset of 4096 by 8 bytes, please minimize large stack variables.
Estimated function frame size: 4352 bytes.
Error: A function call in method <...ConfirmAccounts as Accounts>::try_accounts overwrites values in the frame.

Error: Function <missionx_tokens::instructions::migrate::MigrateAccounts as Accounts>::try_accounts
Stack offset of 5256 exceeded max offset of 4096 by 1160 bytes, please minimize large stack variables.
Estimated function frame size: 5568 bytes.
```

Accesses past the frame are undefined behavior in the SBF VM. They either fault with an access violation or overwrite the caller's stack data, such as the deserialized accounts or `AccountInfo`s used later by CPIs.

**Impact:**
`complete_missionx` and `migrate` are the only ways to settle a mission (moderator verdict) and to move a mission to `Migrated` with the reserves paid out. If either instruction always fails at runtime, the tokens in `token_vault_pda` and the lamport reserve in `missionx_state` stay locked. `migrate` is 1160 bytes over the limit, so it is the most likely to break. `ConfirmAccounts` is over by only 8 bytes, so its effect depends on what lands in the overflowing slots.

The behavior is undefined: a different toolchain or dependency version can move the frame layout and change the outcome from a clean failure to silent corruption.

Severity is Medium, provisionally: no direct theft, but a possible permanent lock of mission funds. It will be revised once the runtime effect is confirmed.

**Proof of concept:** TODO, a LiteSVM test in `audit/poc/tests/` that runs `complete_missionx` and `migrate` on the audited build and on a build with [`m01-box-fix.patch`](m01-box-fix.patch).

**Recommendations:**
Move the remaining large accounts to the heap with `Box`. The full change is in [`m01-box-fix.patch`](m01-box-fix.patch). With it, `cargo-build-sbf` reports no stack errors and the PoC smoke test still passes:

```diff
 pub struct ConfirmAccounts<'info> {
     ...
-    pub moderator_config: Option<Account<'info, ModeratorState>>,
+    pub moderator_config: Option<Box<Account<'info, ModeratorState>>>,
-    pub token_mint: InterfaceAccount<'info, token_interface::Mint>,
+    pub token_mint: Box<InterfaceAccount<'info, token_interface::Mint>>,
-    pub token_vault_pda: InterfaceAccount<'info, token_interface::TokenAccount>,
+    pub token_vault_pda: Box<InterfaceAccount<'info, token_interface::TokenAccount>>,
     ... // same for creator_ata, player_ata
 }

 pub struct MigrateAccounts<'info> {
     ... // same for token_mint, token_vault_pda, executor_ata,
         // creator_ata, player_ata, fee_recipient_ata
 }
```

`migrate` also needs `Some(&*ctx.accounts.player_ata)` instead of `Some(&ctx.accounts.player_ata)`, because `do_token_payout` takes `Option<&InterfaceAccount<..>>`.

Treat the `Stack offset ... exceeded` message from `cargo-build-sbf` as a build failure in CI, so that such builds are never deployed.

To build the fixed program:

```sh
git apply audit/m01-box-fix.patch
cargo-build-sbf --tools-version v1.52
git apply -R audit/m01-box-fix.patch
```

## M-02: The mint is sized before `MetadataPointer` is added, so `create_missionx` always fails while `metadata_authority` is set

**Location:**
- `src/instructions/create_missionx.rs`, `create_missionx`: `mint_space` computed from an empty extension list (L124-128), mint created with that size (L130-141), `MetadataPointer` pushed and initialized afterwards (L143-157)
- `src/instructions/init.rs` / `src/instructions/set_global_config.rs`: `config.metadata_authority` is set from instruction arguments

**Description:**
A Token-2022 mint stores its extensions after the base `Mint` data: the base is padded to 165 bytes, followed by a 1-byte `AccountType` and TLV entries. A mint without extensions is exactly 82 bytes. A mint with `MetadataPointer` is 234 bytes (165 + 1 + 4-byte TLV header + 64 bytes of data). An account's size is fixed when `create_account` allocates it, and the program cannot resize an account owned by Token-2022 afterwards.

`create_missionx` computes the mint size before it decides which extensions to add:

```rust
let mut token_extensions: Vec<ExtensionType> = vec![];

let mint_space =
    ExtensionType::try_calculate_account_len::<spl_token_2022::state::Mint>(&token_extensions)?; // 82
let mint_balance = ctx.accounts.rent.minimum_balance(mint_space).max(1);

system_program::create_account(/* ... */ mint_balance, mint_space as u64, &config.token_program)?;

if let Some(metadata_authority) = ctx.accounts.config.metadata_authority {
    token_extensions.push(ExtensionType::MetadataPointer); // too late: the vector is never read again
    token_interface::metadata_pointer_initialize(/* mint */ ..., Some(metadata_authority), None)?;
}
```

`token_extensions` is only an input to `try_calculate_account_len`, which returns a byte count. It is not passed to Token-2022. `metadata_pointer_initialize` names the extension in its own instruction data and writes it into the existing mint account. Token-2022 unpacks the 82-byte buffer, finds no room for `AccountType` and a TLV entry, and fails in `init_extension` with `InvalidAccountData`. The `push` that follows the size computation has no effect.

When `metadata_authority` is `None` (the case covered by the project's own flows) the `if let` block is skipped, so the 82-byte mint is correct. The bug shows only when the metadata feature is turned on.

`set_options` makes this harder to notice: it writes `cfg.metadata_authority = metadata_authority` unconditionally, while every other field is only updated when `Some`. Every config update that does not pass the key clears it, so mission creation starts working again. Passing the key breaks it again.

**Impact:**
While `config.metadata_authority` is `Some`, set at `init` or with `set_options`, every `create_missionx` call reverts. No mission can be created, and every other instruction depends on an existing mission, so the protocol cannot be used. No funds are lost: the whole transaction reverts, including the `payout` and `creation_fee` transfers. The owner can restore creation only by setting `metadata_authority` back to `None`, so the metadata pointer feature can never be used.

**Proof of concept:** `audit/poc/tests/m02-metadata-pointer-size.test.ts` (`npx tsx --test tests/m02-metadata-pointer-size.test.ts` in `audit/poc`). It initializes the protocol with a `metadata_authority` and calls `create_missionx`. A control test repeats the call with `metadata_authority = None`.

```
mint size without extensions      : 82 bytes (what create_missionx allocates)
mint size with MetadataPointer    : 234 bytes (what Token-2022 needs)

--- create_missionx logs (metadata_authority set)
Program log: Instruction: CreateMissionx
... 4 successful System Program CPIs: missionx_state init, payout, creation_fee, mint create_account (82 bytes) ...
Program TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb invoke [2]
Program log: MetadataPointerInstruction::Initialize
Program log: Error: InvalidAccountData
Program TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb failed: invalid account data for instruction
Program 79Ltf6NgMwa7pdyBqTuyHmmoeHJ5bRYZsBRuWfa4voHG failed: invalid account data for instruction

control: mission created, mint size 82 bytes
```

**Recommendations:**
Build the extension list before computing the size. `mint_balance` follows from `mint_space`, so rent is adjusted as well:

```diff
     let mut token_extensions: Vec<ExtensionType> = vec![];
+    if ctx.accounts.config.metadata_authority.is_some() {
+        token_extensions.push(ExtensionType::MetadataPointer);
+    }

     let mint_space =
         ExtensionType::try_calculate_account_len::<spl_token_2022::state::Mint>(&token_extensions)?;
     ...
     system_program::create_account(...)?;

     if let Some(metadata_authority) = ctx.accounts.config.metadata_authority {
-        token_extensions.push(ExtensionType::MetadataPointer);
-
         token_interface::metadata_pointer_initialize(...)?;
     }
```

Also:
- In `set_options`, update `metadata_authority` only when explicitly requested (for example `Option<Option<Pubkey>>`, or a separate instruction), like the other fields.
- Extensions exist only in Token-2022, so require `config.token_program == spl_token_2022::ID` in `init` / `set_options` whenever `metadata_authority` is set.
- Even with the fix, `metadata_address` is left `None`. Valid token metadata (Token-2022 `TokenMetadata` or Metaplex) can only be created with a signature from the mint authority, which is the `missionx_state` PDA, and the program never signs for that. The metadata flow should be completed in the program, or the feature removed.

## M-03: `switch_ban_to_failed` accepts a mission whose trade status was never saved and reopens trading in any state

**Location:**
- `src/instructions/moderate.rs`, `ban_active` (L98): `is_blocked = true` is always set (L108), but `old_trade_status` is saved only when `ban_sell` is true and the status is `Closed`, `Open` or `MigrationRequired` (L109-115)
- `src/instructions/moderate.rs`, `switch_ban_to_failed` (L183): the `old_trade_status.map_or(true, ...)` check (L190) and the unconditional `trade_status = Open` (L196)

**Description:**
`switch_ban_to_failed` is meant for missions that were tradable when they were banned. Failing them reopens trading for `fail_grace_period`, so holders can sell. To enforce this, it checks the trade status that `ban_active` saved:

```rust
require!(ctx.accounts.missionx_state.is_blocked, MissionxErrors::MissionxUnblocked);
require!(ctx.accounts.missionx_state.old_trade_status.map_or(true, |s| s == MissionxTradeStatus::Open), MissionxErrors::MissionxNotTradable);
...
missionx_state.missionx_status = MissionxStatus::Failed;
missionx_state.trade_status = MissionxTradeStatus::Open;
```

`ban_active` does not always save that status:

```rust
missionx_state.is_blocked = true;
if ban_sell {
    match missionx_state.trade_status {
        Closed | Open | MigrationRequired => {
            if missionx_state.old_trade_status.is_none() {
                missionx_state.old_trade_status = Some(missionx_state.trade_status);
            }
            missionx_state.trade_status = MissionxTradeStatus::Banned
        },
        Banned | Migrated | Withdrawn => (),
    }
}
```

When nothing is saved, `old_trade_status` stays `None`, `map_or(true, ...)` lets it through, and `trade_status` is set to `Open` regardless of its real value:

| `trade_status` when banned | `ban_active(false)` | `ban_active(true)` | After `switch_ban_to_failed` |
|---|---|---|---|
| `Closed` (approved, no player yet) | accepted | rejected (saved `Closed`) | `Open` |
| `Open` | accepted | accepted | `Open` (intended) |
| `MigrationRequired` | accepted | rejected (saved `MigrationRequired`) | `Open` |
| `Migrated` | accepted | accepted | `Open` |
| `Withdrawn` | accepted | accepted | `Open` |

`ban_active` only rejects `Unverified` missions, so `Completed`, `Withdrawn` and `Censored` missions can be banned and failed as well.

Banning without freezing sells (`ban_sell = false`) while a case is reviewed, then failing the mission, is a normal moderator workflow. No malicious moderator is needed.

**Impact:**
- A mission that never had trading gets an open market on an already failed mission, with a new `fail_grace_period` window.
- After `MigrationRequired` or `Migrated`, the bonding curve trades again on reserves that no longer match the SOL and tokens held by the program. [M-05](#m-05-sell-pays-from-sol-the-curve-no-longer-holds-after-migrate-draining-the-payout-and-wrapping-reserve0) shows how this lets holders take the creator's payout and how a wrapped `reserve0` makes a later buyer pay far above `pay_cap`.
- A `Withdrawn` mission becomes `Failed` again and passes the `withdraw_from_missionx` check once more after the grace period (from reading the code, not covered by the PoC).

Severity is Medium: it needs a moderator action, but an ordinary one, and it is the entry point for M-05.

**Proof of concept:** `audit/poc/tests/m03-switch-ban-reopens-closed-trading.test.ts` (`npx tsx --test tests/m03-switch-ban-reopens-closed-trading.test.ts` in `audit/poc`). It shows the `Closed` case. A control test repeats it with `ban_sell = true`, which is rejected.

```
approved, no player:                 status=open, trade=closed, is_blocked=false, old_trade_status=None, fail_ts=None
buy before the ban:                  rejected with MissionxNotTradable
after ban_active(ban_sell=false):    status=open, trade=closed, is_blocked=true, old_trade_status=None, fail_ts=None
after switch_ban_to_failed(false):   status=failed, trade=open, is_blocked=false, old_trade_status=None, fail_ts=1765000000
buy after the switch:                succeeded, trader got 1000000000000000 token units, reserve0 0 -> 27675277 lamports
sell after the switch:               succeeded

after ban_active(ban_sell=true):    status=open, trade=banned, is_blocked=true, old_trade_status=closed, fail_ts=None
switch_ban_to_failed:                rejected with MissionxNotTradable (intended behaviour)
```

**Recommendations:**
Check the trade status the mission had before the ban, falling back to the current one when nothing was saved:

```diff
-    require!(ctx.accounts.missionx_state.old_trade_status.map_or(true, |s| s == MissionxTradeStatus::Open), MissionxErrors::MissionxNotTradable);
+    let state = &ctx.accounts.missionx_state;
+    require!(
+        state.old_trade_status.unwrap_or(state.trade_status) == MissionxTradeStatus::Open,
+        MissionxErrors::MissionxNotTradable
+    );
```

Also restrict `ban_active` and `switch_ban_to_failed` to the mission statuses they are meant for (`Open` / `Accepted`), so finished missions cannot be failed again.

This closes the only way out found for the locked missions in [M-04](#m-04-unchecked-reserve1-subtraction-in-buy-lets-the-curve-sell-the-reserved-payout-tokens-and-blocks-migration), so the two fixes should go together.

## M-04: Unchecked `reserve1` subtraction in `buy` lets the curve sell the reserved payout tokens and blocks migration

**Location:**
- `src/instructions/buy.rs`, `buy`: `missionx_state.reserve1 -= effective_buy_amount` (L105)
- `src/instructions/init.rs` / `src/instructions/set_global_config.rs`: `v0`, `v1` and `migration_threshold` are stored without checking them against the token supply

**Description:**
At creation the vault receives 1B tokens. 985M of them are for sale (`reserve1`), and 15M are reserved for `token_player_payout` and `token_creator_payout`. `buy` prices tokens from the virtual reserve `v1 + reserve1`, so the curve itself does not stop at `reserve1`, and the handler never checks that `effective_buy_amount <= reserve1`:

```rust
missionx_state.reserve0 += effective_sol_spend;
missionx_state.reserve1 -= effective_buy_amount; // no check
```

`Cargo.toml` does not enable `overflow-checks`, so in the release build the subtraction wraps to a value close to `2^64` instead of panicking. The token transfer that follows succeeds as long as the vault, which also holds the reserved tokens, has enough balance.

The curve can sell more than `reserve1` before migration when:

```
v1 * migration_threshold > initial_reserve1 * v0
```

With the default `migration_threshold` of 82.2 SOL and `v0` = 30 SOL, this happens for `v1` above about 359.5M tokens. Neither `init` nor `set_options` rejects such values. The project does not document its production `v0` / `v1`, so whether a live deployment is affected depends on its configuration.

**Impact:**
On a deployment with such a configuration, any buyer can trigger the bug with an ordinary purchase:

- The buyer receives tokens reserved for the player and creator, and the vault can no longer cover both payouts.
- If `migration_threshold` is reached after the wrap, `migrate` always fails, because it tries to transfer the wrapped `reserve1` from the vault. Trading is already closed in `MigrationRequired`, so the collected SOL (82.2 SOL by default) is locked in the mission PDA and holders cannot sell. The only way out found is for a moderator to ban the mission and call `switch_ban_to_failed`, which reopens sells ([M-03](#m-03-switch_ban_to_failed-accepts-a-mission-whose-trade-status-was-never-saved-and-reopens-trading-in-any-state)).

Severity is Medium: funds are affected, but only with a configuration that the owner controls.

**Proof of concept:** `audit/poc/tests/m04-reserve1-underflow.test.ts` (`npx tsx --test tests/m04-reserve1-underflow.test.ts` in `audit/poc`). It runs one scenario per impact, plus a control with `v1` = 100M where `migrate` succeeds. All use `v0` = 30 SOL. The PoC was run on a build with [`m01-box-fix.patch`](m01-box-fix.patch), so the `migrate` failure is not caused by M-01. The patch does not touch `buy.rs`.

```
bought 995M with reserve1 = 985M
reserve1 after: 18436744073709551616 (2^64 - 10000000000000000)
vault after:    5M, owed to player and creator: 15M

threshold reached: reserve0 = 82200000000 lamports, reserve1 = 18439043538950193328
migrate: Program log: Error: insufficient funds
         Program TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb failed: custom program error: 0x1
sell: MissionxNotTradable until a moderator bans and fails the mission

control: migrated, executor received 190.106951M tokens
```

**Recommendations:**
1. Use checked arithmetic, so a purchase can never exceed `reserve1`:

```diff
-        missionx_state.reserve1 -= effective_buy_amount;
+        missionx_state.reserve1 = missionx_state.reserve1
+            .checked_sub(effective_buy_amount)
+            .ok_or(MissionxErrors::MathOverflow)?;
```

2. Validate the curve at the end of `init` and `set_options`. The first change alone protects the reserved tokens, but with an unsafe `v1` the purchase that should reach `migration_threshold` would then always revert, so the mission could never migrate:

```rust
let for_sale = MINT_AMOUNT
    .checked_sub(config.get_token_reserved())
    .ok_or(MissionxErrors::MathOverflow)?;
require!(
    config.v1 as u128 * config.migration_threshold as u128 <= for_sale as u128 * config.v0 as u128,
    MissionxErrors::MathOverflow // or a dedicated error
);
```

3. Set `overflow-checks = true` under `[profile.release]`. The same unchecked `+=` / `-=` pattern is used in other handlers.

With change 1 the unsafe purchases revert, and with change 2 `init` rejects both unsafe configurations. The other PoC tests, including the control, still pass.

## M-05: `sell` pays from SOL the curve no longer holds after `migrate`, draining the payout and wrapping `reserve0`

**Location:**
- `src/instructions/migrate.rs`, `migrate`: `reserve1` tokens (L149) and `reserve0` SOL (L166-169) are sent out, but neither reserve is reset
- `src/instructions/sell.rs`, `sell`: `reserve0 -= sol_out` (L82) is unchecked, and the lamports are taken with `sub_lamports(sol_out)` (L101)
- `src/instructions/buy.rs`, `buy`: `pay_cap` is checked (L80) before `effective_sol_spend` is recomputed as `migration_threshold - reserve0` (L82-83)

**Description:**
In normal trading `sell` cannot push `reserve0` below zero. A holder can only sell tokens bought on the curve, and the rounding of `get_amount_in` favors the protocol. The behaviour tests in `audit/poc/tests/sell.test.ts` confirm this, including 90 random trades by three traders. Two things break that assumption:

1. `migrate` transfers the SOL and tokens to the executor but leaves `reserve0` and `reserve1` unchanged. If trading is reopened afterwards, which [M-03](#m-03-switch_ban_to_failed-accepts-a-mission-whose-trade-status-was-never-saved-and-reopens-trading-in-any-state) allows, `sell` prices tokens against SOL the mission no longer has. `sub_lamports` takes it from whatever the PDA still holds: the creator's payout.
2. The player and creator payout tokens (1.5% of the supply) were never bought on the curve. When they are sold after everyone else has sold, `sol_out` is larger than `reserve0`:

```rust
missionx_state.reserve0 -= sol_out;      // wraps, the release build has no overflow checks
missionx_state.reserve1 += sell_amount;
...
missionx_state.sub_lamports(sol_out)?;   // the only check: the PDA must hold sol_out lamports
```

`sub_lamports` is not a real guard: anyone can transfer lamports to the PDA first. The donor gets them back through the sale itself.

Once `reserve0` has wrapped, `buy` takes every purchase as crossing the threshold, because `reserve0 + effective_sol_spend >= migration_threshold`. It then wraps again in `migration_threshold - reserve0` and charges about `migration_threshold` SOL. `pay_cap` was checked against the original price before this recomputation, so it does not limit the charge.

**Impact:**
Both scenarios require a moderator to fail a mission that reached `MigrationRequired` or `Migrated`, through `ban_active` + `switch_ban_to_failed` (M-03):

- **Accepted, migrated mission whose player did not deliver.** Failing it is an ordinary moderator action. Any holder can then sell into the stale curve and take the creator's payout. `switch_ban_to_failed` does not refund the payout: it stays in the PDA until `withdraw_from_missionx` sends it to the owner, and the sale takes it first. PoC: a 10 SOL payout is drained by one sale.
- **Completed mission that is failed afterwards.** The payout is already paid, so the PDA holds only rent. The creator donates 0.14 SOL, sells the 5M payout tokens and wraps `reserve0`, at a net cost of 0.0038 SOL. The next buyer asks for 1,000 tokens with `pay_cap` = 0.01 SOL and is charged 83.16 SOL for 799.9M tokens. The player then sells the 10M payout tokens for 3.70 SOL. The PDA can no longer cover the curve, so the victim cannot sell everything back and loses at least 5.35 SOL.

Severity is Medium: the losses are real and reach ordinary buyers, but a moderator must fail a migrated or completed mission first. The second scenario also needs a buyer with more than 83 SOL. Without that, buys just revert.

**Proof of concept:** `audit/poc/tests/m05-sell-after-migration-drains-payout.test.ts` (`npx tsx --test tests/m05-sell-after-migration-drains-payout.test.ts` in `audit/poc`). It runs three scenarios plus a control that shows `sell` is rejected on a migrated mission without the ban. The PoC was run on a build with [`m01-box-fix.patch`](m01-box-fix.patch), which does not touch `sell.rs` or `buy.rs`.

```
before sell: reserve0 = 82.2000 SOL, real balance = 10.0036 SOL (payout + rent)
after sell:  reserve0 = 72.2000 SOL, real balance = 0.0036 SOL
trader received 9.9000 SOL for 28.386195M tokens

sell of 5M payout tokens: sol_out = 0.1376 SOL, reserve0 1 -> 18446744073571936939

donated 0.1400 SOL, net cost 0.0038 SOL, reserve0 1 -> 18446744073571936939
victim: wanted 1000 tokens, pay_cap 0.0100 SOL
victim: got 799893048 tokens, paid 83.1610 SOL
player sells 10M payout tokens for 3.7013 SOL
victim cannot sell everything back; after taking all SOL left, final loss 5.3457 SOL

control: sell rejected with MissionxNotTradable
```

**Recommendations:**
1. Fix M-03 so trading is never reopened after `MigrationRequired` / `Migrated`.
2. Reset the reserves in `migrate` once they are paid out:

```diff
     let reserve = missionx_state.reserve0;
     missionx_state.sub_lamports(reserve)?;
+    missionx_state.reserve0 = 0;
+    missionx_state.reserve1 = 0;
```

3. Use checked arithmetic in `sell`, so a sale can never pay more than `reserve0`:

```diff
-    missionx_state.reserve0 -= sol_out;
-    missionx_state.reserve1 += sell_amount;
+    missionx_state.reserve0 = missionx_state.reserve0.checked_sub(sol_out).ok_or(MissionxErrors::MathOverflow)?;
+    missionx_state.reserve1 = missionx_state.reserve1.checked_add(sell_amount).ok_or(MissionxErrors::MathOverflow)?;
```

4. In `buy`, check `pay_cap` against the final `effective_sol_spend` (ideally including the fee), not only the first quote.

These fixes were not built and tested in this review.
