#![allow(unused_imports)]

use poc::{
    expect_ok, fetch_config, initialize_protocol_config, mint_supply, preview_stake_liquid,
    program_so_path, stake_liquid, stake_liquid_ix, stake_vault_pda, stx_mint_pda, token_balance,
    unstake_liquid, Env, DEFAULT_LIQUID_RATE_BPS, DEFAULT_LOCKED_RATE_BPS, ONE_TOKEN,
};
use poc::token2022::{
    setup_with_transfer_fee,
};
use solana_sdk::{pubkey::Pubkey, signer::Signer};

fn main() {
    // Program + admin + classic SPL Token mint for token X.
    // let mut env: Env = poc::setup();
    let mut env: Env = setup_with_transfer_fee(1_000, u64::MAX);
    println!("program: {}", program_so_path());

    expect_ok(
        initialize_protocol_config(&mut env, DEFAULT_LIQUID_RATE_BPS, DEFAULT_LOCKED_RATE_BPS),
        "initialize",
    );

    let (alice, alice_ata) = env.create_user(1_000 * ONE_TOKEN);
    println!("alice: {} (token X balance: {})", alice.pubkey(), token_balance(&env.svm, &alice_ata));

    // PoC steps go here.
    print_state(&env, &alice.pubkey(), "before stake_liquid");

    expect_ok(
        stake_liquid(&mut env, &alice, 100 * ONE_TOKEN),
        "stake_liquid",
    );

    print_state(&env, &alice.pubkey(), "after stake_liquid");
}

/// Prints alice's balances, `config.total_staked`, the real stake vault balance and stX supply.
fn print_state(env: &Env, user: &Pubkey, label: &str) {
    let user_x = token_balance(&env.svm, &env.token_ata(user));
    // stX ATA is created on the first stake_liquid.
    let stx_ata = env.stx_ata(user);
    let user_stx = env.svm.get_account(&stx_ata).map_or(0, |_| token_balance(&env.svm, &stx_ata));
    let total_staked = fetch_config(&env.svm).total_staked;
    let vault = token_balance(&env.svm, &stake_vault_pda());
    let stx_supply = mint_supply(&env.svm, &stx_mint_pda());

    println!("--- {label}");
    println!("alice token X ATA     : {}", fmt(user_x));
    println!("alice stX ATA         : {}", fmt(user_stx));
    println!("config.total_staked   : {}", fmt(total_staked));
    println!("stake_vault balance   : {}", fmt(vault));
    println!("stX minted (supply)   : {}", fmt(stx_supply));
}

/// Base units -> "whole.fraction (base units)".
fn fmt(amount: u64) -> String {
    format!("{}.{:06} ({amount})", amount / ONE_TOKEN, amount % ONE_TOKEN)
}
