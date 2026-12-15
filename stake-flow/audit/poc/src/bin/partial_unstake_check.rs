//! Checks `partial_unstake` accounting and its combinations with other instructions.
//!
//! Scenario A: claim -> partial_unstake -> claim -> unstake_locked (reward_debt bookkeeping, H-01).
//! Scenario B: claim -> operator lowers the locked rate -> partial_unstake / claim revert.
//! Run: `cargo run --bin partial_unstake_check` (locked staking only, M-01 does not apply).

use poc::{
    claim_rewards, custom_error, expect_ok, fetch_user_stake, initialize_protocol_config, setup, stake_locked,
    partial_unstake, token_balance, unstake_locked, update_reward_rates, warp_seconds, Env, ONE_TOKEN,
};
use solana_sdk::{signature::Keypair, signer::Signer};

const YEAR: i64 = 365 * 24 * 60 * 60;
/// StakeFlowError::ArithmeticOverflow
const ARITHMETIC_OVERFLOW: u32 = 6009;

fn main() {
    scenario_a();
    scenario_b();
}

fn scenario_a() {
    println!("===== A: claim -> partial_unstake -> claim -> unstake_locked (10% APR)");
    let mut env = setup();
    expect_ok(initialize_protocol_config(&mut env, 500, 1_000), "initialize");
    let (bob, bob_ata) = env.create_user(1_000 * ONE_TOKEN);
    // Extra principal in the vault so overpayments do not revert.
    let (alice, _) = env.create_user(1_000 * ONE_TOKEN);
    expect_ok(stake_locked(&mut env, &alice, 1_000 * ONE_TOKEN), "alice stake_locked");
    expect_ok(stake_locked(&mut env, &bob, 1_000 * ONE_TOKEN), "bob stake_locked");

    warp_seconds(&mut env.svm, YEAR);
    step(&mut env, &bob, &bob_ata, "year 1: claim_rewards", |e, u| claim_rewards(e, u));
    step(&mut env, &bob, &bob_ata, "year 1: partial_unstake 400", |e, u| partial_unstake(e, u, 400 * ONE_TOKEN));

    warp_seconds(&mut env.svm, YEAR);
    step(&mut env, &bob, &bob_ata, "year 2: claim_rewards", |e, u| claim_rewards(e, u));
    step(&mut env, &bob, &bob_ata, "year 2: unstake_locked", |e, u| unstake_locked(e, u));

    // Fair: 1000 for year 1 at 10% = 100; 600 for year 2 at 10% = 60; principal 1000.
    let fair = 1_000 * ONE_TOKEN + 100 * ONE_TOKEN + 60 * ONE_TOKEN;
    let got = token_balance(&env.svm, &bob_ata);
    println!("bob received {} , fair {} , overpaid {}", fmt(got), fmt(fair), fmt(got - fair));
}

fn scenario_b() {
    println!("\n===== B: claim at 10%, operator lowers rate to 5%, then partial_unstake");
    let mut env = setup();
    expect_ok(initialize_protocol_config(&mut env, 500, 1_000), "initialize");
    let (bob, bob_ata) = env.create_user(1_000 * ONE_TOKEN);
    expect_ok(stake_locked(&mut env, &bob, 1_000 * ONE_TOKEN), "bob stake_locked");

    warp_seconds(&mut env.svm, YEAR);
    step(&mut env, &bob, &bob_ata, "claim_rewards at 10%", |e, u| claim_rewards(e, u));
    expect_ok(update_reward_rates(&mut env, 500, 500), "update_reward_rates 5%");
    println!("operator: locked rate 10% -> 5% (accrued is now 50 < reward_debt 100)");

    let res = partial_unstake(&mut env, &bob, 500 * ONE_TOKEN);
    println!("partial_unstake 500   : error {:?} (ArithmeticOverflow = {ARITHMETIC_OVERFLOW})", custom_error(&res));
    assert_eq!(custom_error(&res), Some(ARITHMETIC_OVERFLOW));
    let res = claim_rewards(&mut env, &bob);
    println!("claim_rewards         : error {:?}", custom_error(&res));

    // Accrual at 5% needs another full year to reach the debt of 100 again.
    warp_seconds(&mut env.svm, YEAR - 60);
    let res = partial_unstake(&mut env, &bob, 500 * ONE_TOKEN);
    println!("~1 year later         : partial_unstake error {:?}", custom_error(&res));
    warp_seconds(&mut env.svm, 120);
    step(&mut env, &bob, &bob_ata, "2 years total: partial_unstake 500", |e, u| partial_unstake(e, u, 500 * ONE_TOKEN));
}

fn step(env: &mut Env, user: &Keypair, ata: &solana_sdk::pubkey::Pubkey, label: &str, f: impl FnOnce(&mut Env, &Keypair) -> poc::TxResult) {
    let before = token_balance(&env.svm, ata);
    expect_ok(f(env, user), label);
    let paid = token_balance(&env.svm, ata) - before;
    let state = env
        .svm
        .get_account(&poc::user_stake_pda(&user.pubkey()))
        .map(|_| fetch_user_stake(&env.svm, &user.pubkey()));
    match state {
        Some(s) => println!("{label:<38}: paid {} | amount {} | reward_debt {}", fmt(paid), fmt(s.amount), fmt(s.reward_debt)),
        None => println!("{label:<38}: paid {} | position closed", fmt(paid)),
    }
}

fn fmt(amount: u64) -> String {
    format!("{}.{:06}", amount / ONE_TOKEN, amount % ONE_TOKEN)
}
