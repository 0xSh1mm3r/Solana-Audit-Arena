//! H-02: locked rewards are paid out of liquid stakers' principal.
//!
//! Locked and liquid principal share `stake_vault`. Locked rewards are paid from
//! that vault, but nothing ever funds it with rewards: `deposit_yield` goes to
//! `reserve_vault`, and `total_staked` is not reduced when locked rewards are paid.
//! An honest locked staker (no `claim_rewards`, so no H-01) is enough to make the
//! liquid stakers' principal unrecoverable.
//!
//! Needs a build where `stake_liquid` works (M-01 fixed):
//! `STAKE_FLOW_SO=<patched .so> cargo run --bin unfunded_locked_rewards`

use poc::{
    custom_error, deposit_yield, expect_ok, fetch_config, initialize_protocol_config, preview_unstake_liquid,
    program_so_path, reserve_vault_pda, set_liquidity_manager, setup, stake_liquid, stake_locked,
    stake_vault_pda, token_balance, unstake_liquid, unstake_locked, warp_seconds, DEFAULT_LIQUID_RATE_BPS,
    DEFAULT_LOCKED_RATE_BPS, ONE_TOKEN,
};
use solana_sdk::signer::Signer;

const YEAR: i64 = 365 * 24 * 60 * 60;
/// StakeFlowError::InsufficientVaultBalance
const INSUFFICIENT_VAULT_BALANCE: u32 = 6015;

fn main() {
    let mut env = setup();
    println!("program: {}", program_so_path());
    // Default rates: liquid 5% APR, locked 10% APR.
    expect_ok(
        initialize_protocol_config(&mut env, DEFAULT_LIQUID_RATE_BPS, DEFAULT_LOCKED_RATE_BPS),
        "initialize",
    );

    let stake = 1_000 * ONE_TOKEN;
    let (alice, alice_ata) = env.create_user(stake);
    let (bob, bob_ata) = env.create_user(stake);
    let (manager, _) = env.create_user(100 * ONE_TOKEN);
    expect_ok(set_liquidity_manager(&mut env, &manager.pubkey()), "set_liquidity_manager");

    expect_ok(stake_liquid(&mut env, &alice, stake), "alice stake_liquid");
    expect_ok(stake_locked(&mut env, &bob, stake), "bob stake_locked");
    print_state(&env, "alice stake_liquid 1000, bob stake_locked 1000");

    warp_seconds(&mut env.svm, YEAR);

    // The manager does its job and brings yield back. It lands in reserve_vault.
    expect_ok(deposit_yield(&mut env, &manager, 100 * ONE_TOKEN), "deposit_yield");
    print_state(&env, "1 year later: manager deposit_yield 100");

    let alice_stx = token_balance(&env.svm, &env.stx_ata(&alice.pubkey()));
    println!(
        "alice stX {} would redeem for {} (5% liquid APR never accrues)",
        fmt(alice_stx),
        fmt(preview_unstake_liquid(&env.svm, alice_stx))
    );

    // Bob exits honestly, without claim_rewards.
    expect_ok(unstake_locked(&mut env, &bob), "bob unstake_locked");
    print_state(&env, "bob unstake_locked: 1000 principal + 100 rewards from stake_vault");
    println!("bob received          : {}", fmt(token_balance(&env.svm, &bob_ata)));

    let res = unstake_liquid(&mut env, &alice, alice_stx);
    let code = custom_error(&res);
    println!("\nalice unstake_liquid  : {}", match &res {
        Ok(_) => "ok".to_string(),
        Err(_) => format!("FAILED, custom error {code:?} (InsufficientVaultBalance = {INSUFFICIENT_VAULT_BALANCE})"),
    });
    assert_eq!(code, Some(INSUFFICIENT_VAULT_BALANCE), "alice cannot withdraw her principal");
    println!("alice token X ATA     : {}", fmt(token_balance(&env.svm, &alice_ata)));
}

fn print_state(env: &poc::Env, label: &str) {
    let cfg = fetch_config(&env.svm);
    println!("--- {label}");
    println!("stake_vault balance   : {}", fmt(token_balance(&env.svm, &stake_vault_pda())));
    println!("reserve_vault balance : {}", fmt(token_balance(&env.svm, &reserve_vault_pda())));
    println!("config.total_staked   : {}", fmt(cfg.total_staked));
    println!("config.total_locked   : {}", fmt(cfg.total_locked));
}

fn fmt(amount: u64) -> String {
    format!("{}.{:06} ({amount})", amount / ONE_TOKEN, amount % ONE_TOKEN)
}
