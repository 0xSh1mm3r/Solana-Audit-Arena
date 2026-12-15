//! PoC: M-03 — payouts ignore the Token-2022 transfer fee and have no minimum-output check.
//!
//! Run: `cargo run --bin unstake_fee_loss`
//! Against another build: `STAKE_FLOW_SO=<path to .so> cargo run --bin unstake_fee_loss`

#![allow(unused_imports)]

use poc::{
    expect_ok, fetch_config, initialize_protocol_config, mint_supply, preview_unstake_liquid,
    program_so_path, stake_liquid, stake_vault_pda, stx_mint_pda, token_balance, unstake_liquid,
    Env, DEFAULT_LIQUID_RATE_BPS, DEFAULT_LOCKED_RATE_BPS, ONE_TOKEN,
};
use poc::token2022::{fee_for, setup_with_transfer_fee};
use solana_sdk::{pubkey::Pubkey, signature::Keypair, signer::Signer};

fn main() {
    // Program + admin + Token-2022 mint for token X with a 10% transfer fee, no cap.
    let mut env: Env = setup_with_transfer_fee(1_000, u64::MAX);
    println!("program: {}", program_so_path());

    expect_ok(
        initialize_protocol_config(&mut env, DEFAULT_LIQUID_RATE_BPS, DEFAULT_LOCKED_RATE_BPS),
        "initialize",
    );

    let (alice, _) = env.create_user(1_000 * ONE_TOKEN);
    let (bob, _) = env.create_user(1_000 * ONE_TOKEN);
    println!("alice: {}", alice.pubkey());
    println!("bob  : {}", bob.pubkey());

    // 1. Both users stake 100 tokens.
    expect_ok(stake_liquid(&mut env, &alice, 100 * ONE_TOKEN), "alice stake_liquid");
    expect_ok(stake_liquid(&mut env, &bob, 100 * ONE_TOKEN), "bob stake_liquid");
    print_state(&env, &[("alice", &alice), ("bob", &bob)], "after alice and bob stake 100 each");

    // 2. Alice redeems all her stX first: the program sends `tokens_out`,
    //    she receives `tokens_out - fee`.
    let alice_stx = stx_balance(&env, &alice.pubkey());
    redeem(&mut env, "alice", &alice, alice_stx);
    print_state(&env, &[("alice", &alice), ("bob", &bob)], "after alice unstakes all");

    // 3. Bob tries to redeem all his stX: the vault is short.
    let bob_stx = stx_balance(&env, &bob.pubkey());
    println!("\n>>> bob unstake_liquid({})", fmt(bob_stx));
    match unstake_liquid(&mut env, &bob, bob_stx) {
        Ok(_) => println!("unexpected: full unstake succeeded"),
        Err(e) => println!("reverted: {:?}", e.err),
    }

    // 4. Bob redeems the most the vault can pay out.
    let cfg = fetch_config(&env.svm);
    let vault = token_balance(&env.svm, &stake_vault_pda());
    let supply = mint_supply(&env.svm, &stx_mint_pda());
    let max_stx = (vault as u128 * supply as u128 / cfg.total_staked as u128) as u64;
    let bob_received = redeem(&mut env, "bob", &bob, max_stx);
    print_state(&env, &[("alice", &alice), ("bob", &bob)], "after bob unstakes the maximum");

    // 5. Summary for bob.
    println!("\n=== bob: staked {}, received {}, lost {}, stX left {}",
        fmt(100 * ONE_TOKEN),
        fmt(bob_received),
        fmt(100 * ONE_TOKEN - bob_received),
        fmt(stx_balance(&env, &bob.pubkey())),
    );
}

/// Calls `unstake_liquid` and prints what the program sends vs what the user receives.
/// Returns the amount the user actually received.
fn redeem(env: &mut Env, name: &str, user: &Keypair, stx_amount: u64) -> u64 {
    let sent = preview_unstake_liquid(&env.svm, stx_amount);
    let fee = fee_for(&env.svm, &env.stake_mint, sent);
    let before = token_balance(&env.svm, &env.token_ata(&user.pubkey()));

    println!("\n>>> {name} unstake_liquid({})", fmt(stx_amount));
    expect_ok(unstake_liquid(env, user, stx_amount), "unstake_liquid");

    let received = token_balance(&env.svm, &env.token_ata(&user.pubkey())) - before;
    println!("{:<27}: {}", "program sends (tokens_out)", fmt(sent));
    println!("{:<27}: {}", "transfer fee withheld", fmt(fee));
    println!("{:<27}: {}", format!("{name} received"), fmt(received));
    received
}

fn stx_balance(env: &Env, user: &Pubkey) -> u64 {
    let stx_ata = env.stx_ata(user);
    env.svm.get_account(&stx_ata).map_or(0, |_| token_balance(&env.svm, &stx_ata))
}

/// Prints users' balances, `config.total_staked`, the real stake vault balance and stX supply.
fn print_state(env: &Env, users: &[(&str, &Keypair)], label: &str) {
    println!("\n--- {label}");
    for (name, user) in users {
        let user_x = token_balance(&env.svm, &env.token_ata(&user.pubkey()));
        println!("{name:<5} token X ATA     : {}", fmt(user_x));
        println!("{name:<5} stX ATA         : {}", fmt(stx_balance(env, &user.pubkey())));
    }
    println!("config.total_staked   : {}", fmt(fetch_config(&env.svm).total_staked));
    println!("stake_vault balance   : {}", fmt(token_balance(&env.svm, &stake_vault_pda())));
    println!("stX minted (supply)   : {}", fmt(mint_supply(&env.svm, &stx_mint_pda())));
}

/// Base units -> "whole.fraction (base units)".
fn fmt(amount: u64) -> String {
    format!("{}.{:06} ({amount})", amount / ONE_TOKEN, amount % ONE_TOKEN)
}
