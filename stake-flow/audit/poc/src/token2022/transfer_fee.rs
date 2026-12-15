//! Token-2022 `TransferFee` extension: mint with a fee, change the fee, inspect and
//! collect withheld fees.
//!
//! A fee set with `set_transfer_fee` becomes active only 2 epochs later
//! (`newer_transfer_fee.epoch = current + 2`). Use [`warp_epochs`] or
//! [`set_transfer_fee_now`] to make it apply in a PoC.

use litesvm::LiteSVM;
use solana_clock::Clock;
use solana_sdk::{instruction::Instruction, pubkey::Pubkey, signature::Keypair, signer::Signer};
use spl_token_2022_interface::{
    extension::{
        transfer_fee::{instruction as fee_ix, TransferFeeAmount, TransferFeeConfig},
        BaseStateWithExtensions, ExtensionType, StateWithExtensions,
    },
    state::{Account as TokenAccountState, Mint as MintState},
};

use crate::{
    base_svm, expect_ok, send_ix, send_ixs, Env, TxResult, STAKE_MINT_DECIMALS,
    TOKEN_2022_PROGRAM_ID,
};

/// Slots per epoch used by [`warp_epochs`] (mainnet default).
const SLOTS_PER_EPOCH: u64 = 432_000;

// ─────────────────────────────────────────────────────────────
// Setup
// ─────────────────────────────────────────────────────────────

/// Like [`crate::setup`], but token X is a Token-2022 mint with a transfer fee.
/// Admin is the mint authority, the fee config authority and the withdraw-withheld authority.
/// `fee_bps` is in basis points (10_000 = 100%), `max_fee` is in token base units.
pub fn setup_with_transfer_fee(fee_bps: u16, max_fee: u64) -> Env {
    let (mut svm, admin) = base_svm();
    let stake_mint = create_transfer_fee_mint(
        &mut svm,
        &admin,
        &admin.pubkey(),
        STAKE_MINT_DECIMALS,
        fee_bps,
        max_fee,
    );
    Env { svm, admin, stake_mint, token_program: TOKEN_2022_PROGRAM_ID }
}

/// Creates a Token-2022 mint with the `TransferFeeConfig` extension.
/// `authority` becomes mint authority, fee config authority and withdraw-withheld authority.
pub fn create_transfer_fee_mint(
    svm: &mut LiteSVM,
    payer: &Keypair,
    authority: &Pubkey,
    decimals: u8,
    fee_bps: u16,
    max_fee: u64,
) -> Pubkey {
    let mint = Keypair::new();
    let space = ExtensionType::try_calculate_account_len::<MintState>(&[
        ExtensionType::TransferFeeConfig,
    ])
    .unwrap();
    let lamports = svm.minimum_balance_for_rent_exemption(space);

    let ixs = [
        solana_system_interface::instruction::create_account(
            &payer.pubkey(),
            &mint.pubkey(),
            lamports,
            space as u64,
            &TOKEN_2022_PROGRAM_ID,
        ),
        fee_ix::initialize_transfer_fee_config(
            &TOKEN_2022_PROGRAM_ID,
            &mint.pubkey(),
            Some(authority),
            Some(authority),
            fee_bps,
            max_fee,
        )
        .unwrap(),
        spl_token_2022_interface::instruction::initialize_mint2(
            &TOKEN_2022_PROGRAM_ID,
            &mint.pubkey(),
            authority,
            None,
            decimals,
        )
        .unwrap(),
    ];
    expect_ok(send_ixs(svm, &ixs, payer, &[&mint]), "create transfer fee mint");
    mint.pubkey()
}

// ─────────────────────────────────────────────────────────────
// Changing the fee
// ─────────────────────────────────────────────────────────────

pub fn set_transfer_fee_ix(mint: &Pubkey, authority: &Pubkey, fee_bps: u16, max_fee: u64) -> Instruction {
    fee_ix::set_transfer_fee(&TOKEN_2022_PROGRAM_ID, mint, authority, &[], fee_bps, max_fee).unwrap()
}

/// Schedules a new fee for `env.stake_mint` (signed by admin).
/// It takes effect 2 epochs later; see [`set_transfer_fee_now`].
pub fn set_transfer_fee(env: &mut Env, fee_bps: u16, max_fee: u64) -> TxResult {
    let ix = set_transfer_fee_ix(&env.stake_mint, &env.admin.pubkey(), fee_bps, max_fee);
    send_ix(&mut env.svm, ix, &env.admin, &[])
}

/// Sets a new fee and warps 2 epochs forward, so the fee is active right away.
pub fn set_transfer_fee_now(env: &mut Env, fee_bps: u16, max_fee: u64) {
    expect_ok(set_transfer_fee(env, fee_bps, max_fee), "set_transfer_fee");
    warp_epochs(&mut env.svm, 2);
    assert_eq!(current_fee(&env.svm, &env.stake_mint), (fee_bps, max_fee));
}

/// Moves the Clock sysvar `n` epochs forward. Only `epoch` and `slot` change;
/// `unix_timestamp` is left as is so time-based logic is unaffected.
pub fn warp_epochs(svm: &mut LiteSVM, n: u64) {
    let mut clock = svm.get_sysvar::<Clock>();
    clock.epoch += n;
    clock.slot += n * SLOTS_PER_EPOCH;
    svm.set_sysvar(&clock);
}

// ─────────────────────────────────────────────────────────────
// Reading fee state
// ─────────────────────────────────────────────────────────────

pub fn transfer_fee_config(svm: &LiteSVM, mint: &Pubkey) -> TransferFeeConfig {
    let acc = svm.get_account(mint).unwrap_or_else(|| panic!("mint {mint} not found"));
    let state = StateWithExtensions::<MintState>::unpack(&acc.data).unwrap();
    *state.get_extension::<TransferFeeConfig>().unwrap()
}

pub fn current_epoch(svm: &LiteSVM) -> u64 {
    svm.get_sysvar::<Clock>().epoch
}

/// `(fee_bps, max_fee)` active at the current epoch.
pub fn current_fee(svm: &LiteSVM, mint: &Pubkey) -> (u16, u64) {
    let cfg = transfer_fee_config(svm, mint);
    let fee = cfg.get_epoch_fee(current_epoch(svm));
    (u16::from(fee.transfer_fee_basis_points), u64::from(fee.maximum_fee))
}

/// Fee withheld when transferring `amount` at the current epoch.
pub fn fee_for(svm: &LiteSVM, mint: &Pubkey, amount: u64) -> u64 {
    transfer_fee_config(svm, mint)
        .calculate_epoch_fee(current_epoch(svm), amount)
        .unwrap()
}

/// Amount the destination actually receives when `amount` is sent.
pub fn amount_after_fee(svm: &LiteSVM, mint: &Pubkey, amount: u64) -> u64 {
    amount - fee_for(svm, mint, amount)
}

/// Fees withheld on a token account (not yet harvested to the mint).
pub fn withheld_amount(svm: &LiteSVM, token_account: &Pubkey) -> u64 {
    let acc = svm
        .get_account(token_account)
        .unwrap_or_else(|| panic!("token account {token_account} not found"));
    let state = StateWithExtensions::<TokenAccountState>::unpack(&acc.data).unwrap();
    state
        .get_extension::<TransferFeeAmount>()
        .map(|e| u64::from(e.withheld_amount))
        .unwrap_or(0)
}

// ─────────────────────────────────────────────────────────────
// Collecting withheld fees
// ─────────────────────────────────────────────────────────────

/// Moves withheld fees from `sources` into the mint. Permissionless.
pub fn harvest_withheld_to_mint(env: &mut Env, sources: &[&Pubkey]) -> TxResult {
    let ix = fee_ix::harvest_withheld_tokens_to_mint(&TOKEN_2022_PROGRAM_ID, &env.stake_mint, sources)
        .unwrap();
    send_ix(&mut env.svm, ix, &env.admin, &[])
}

/// Withdraws fees held by the mint to `destination` (signed by admin).
pub fn withdraw_withheld_from_mint(env: &mut Env, destination: &Pubkey) -> TxResult {
    let ix = fee_ix::withdraw_withheld_tokens_from_mint(
        &TOKEN_2022_PROGRAM_ID,
        &env.stake_mint,
        destination,
        &env.admin.pubkey(),
        &[],
    )
    .unwrap();
    send_ix(&mut env.svm, ix, &env.admin, &[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    #[test]
    fn initialize_with_transfer_fee_mint() {
        let mut env = setup_with_transfer_fee(100, u64::MAX);
        expect_ok(
            initialize_protocol_config(&mut env, DEFAULT_LIQUID_RATE_BPS, DEFAULT_LOCKED_RATE_BPS),
            "initialize",
        );
        let cfg = fetch_config(&env.svm);
        assert_eq!(from_anchor(&cfg.stake_token_mint), env.stake_mint);
        assert_eq!(token_balance(&env.svm, &stake_vault_pda()), 0);
    }

    #[test]
    fn fee_change_applies_after_two_epochs() {
        let mut env = setup_with_transfer_fee(100, u64::MAX);
        let (alice, alice_ata) = env.create_user(1_000 * ONE_TOKEN);
        let (_bob, bob_ata) = env.create_user(0);

        expect_ok(set_transfer_fee(&mut env, 1_000, u64::MAX), "set_transfer_fee");
        assert_eq!(current_fee(&env.svm, &env.stake_mint), (100, u64::MAX));

        warp_epochs(&mut env.svm, 2);
        assert_eq!(current_fee(&env.svm, &env.stake_mint), (1_000, u64::MAX));

        let amount = 100 * ONE_TOKEN;
        let expected_fee = fee_for(&env.svm, &env.stake_mint, amount);
        assert_eq!(expected_fee, 10 * ONE_TOKEN);

        let ix = spl_token_2022_interface::instruction::transfer_checked(
            &TOKEN_2022_PROGRAM_ID,
            &alice_ata,
            &env.stake_mint,
            &bob_ata,
            &alice.pubkey(),
            &[],
            amount,
            STAKE_MINT_DECIMALS,
        )
        .unwrap();
        expect_ok(send_ix(&mut env.svm, ix, &alice, &[]), "transfer");

        assert_eq!(token_balance(&env.svm, &bob_ata), amount - expected_fee);
        assert_eq!(withheld_amount(&env.svm, &bob_ata), expected_fee);

        let (_, treasury) = env.create_user(0);
        expect_ok(harvest_withheld_to_mint(&mut env, &[&bob_ata]), "harvest");
        expect_ok(withdraw_withheld_from_mint(&mut env, &treasury), "withdraw withheld");
        assert_eq!(token_balance(&env.svm, &treasury), expected_fee);
    }
}
