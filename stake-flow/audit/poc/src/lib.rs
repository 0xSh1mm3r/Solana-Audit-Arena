//! Helpers for PoCs against the `stake_flow` program.
//!
//! Anchor 0.32 is built on solana 2.x types (`solana-pubkey 2`), while litesvm 0.18
//! uses solana 3/4 (`solana-address`, `solana-instruction 3`). So everything here
//! works in `solana_sdk`/litesvm types, and anchor is only used to serialize
//! instruction data and account lists, and to deserialize program state.
//! Keys are converted via their raw 32 bytes ([`to_anchor`] / [`from_anchor`]).

use anchor_lang::{AccountDeserialize, InstructionData, ToAccountMetas};
use litesvm::{
    types::{FailedTransactionMetadata, TransactionMetadata},
    LiteSVM,
};
use litesvm_token::CreateMint;
use solana_sdk::{
    instruction::{AccountMeta, Instruction},
    pubkey::Pubkey,
    signature::Keypair,
    signer::Signer,
    transaction::Transaction,
};

use spl_token_2022_interface::{
    extension::StateWithExtensions,
    state::{Account as TokenAccountState, Mint as MintState},
};

pub use stake_flow::{ProtocolConfig, UserStake};

pub mod token2022;

// ─────────────────────────────────────────────────────────────
// Constants
// ─────────────────────────────────────────────────────────────

pub const PROGRAM_ID: Pubkey = Pubkey::new_from_array(stake_flow::ID.to_bytes());

/// Path to the built program (`anchor build` at the repo root).
pub const PROGRAM_SO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/deploy/stake_flow.so");

/// Classic SPL Token program.
pub const TOKEN_PROGRAM_ID: Pubkey = Pubkey::new_from_array(anchor_spl::token::ID.to_bytes());
/// Token-2022 program.
pub const TOKEN_2022_PROGRAM_ID: Pubkey = Pubkey::new_from_array(anchor_spl::token_2022::ID.to_bytes());

/// Program binary to load: `$STAKE_FLOW_SO` if set (e.g. a patched build), else [`PROGRAM_SO`].
pub fn program_so_path() -> String {
    std::env::var("STAKE_FLOW_SO").unwrap_or_else(|_| PROGRAM_SO.to_string())
}

pub const SEED_PROTOCOL_CONFIG: &[u8] = b"protocol_config";
pub const SEED_STX_MINT: &[u8] = b"stx_mint";
pub const SEED_STAKE_VAULT: &[u8] = b"stake_vault";
pub const SEED_RESERVE_VAULT: &[u8] = b"reserve_vault";
pub const SEED_USER_STAKE: &[u8] = b"user_stake";

pub const LAMPORTS_PER_SOL: u64 = 1_000_000_000;
pub const STAKE_MINT_DECIMALS: u8 = 6;
/// One whole token X in base units.
pub const ONE_TOKEN: u64 = 10u64.pow(STAKE_MINT_DECIMALS as u32);

pub const DEFAULT_LIQUID_RATE_BPS: u64 = 500; // 5% APR
pub const DEFAULT_LOCKED_RATE_BPS: u64 = 1_000; // 10% APR

// ─────────────────────────────────────────────────────────────
// anchor <-> litesvm type conversion
// ─────────────────────────────────────────────────────────────

pub fn to_anchor(key: &Pubkey) -> anchor_lang::prelude::Pubkey {
    anchor_lang::prelude::Pubkey::new_from_array(key.to_bytes())
}

pub fn from_anchor(key: &anchor_lang::prelude::Pubkey) -> Pubkey {
    Pubkey::new_from_array(key.to_bytes())
}

/// Builds a stake_flow instruction from the anchor-generated structs
/// `stake_flow::instruction::*` (data) and `stake_flow::accounts::*` (accounts).
pub fn anchor_ix(data: impl InstructionData, accounts: impl ToAccountMetas) -> Instruction {
    let metas = accounts
        .to_account_metas(None)
        .into_iter()
        .map(|m| AccountMeta {
            pubkey: from_anchor(&m.pubkey),
            is_signer: m.is_signer,
            is_writable: m.is_writable,
        })
        .collect();
    Instruction {
        program_id: PROGRAM_ID,
        accounts: metas,
        data: data.data(),
    }
}

// ─────────────────────────────────────────────────────────────
// PDA
// ─────────────────────────────────────────────────────────────

pub fn pda(seeds: &[&[u8]]) -> (Pubkey, u8) {
    Pubkey::find_program_address(seeds, &PROGRAM_ID)
}

pub fn protocol_config_pda() -> Pubkey {
    pda(&[SEED_PROTOCOL_CONFIG]).0
}

pub fn stx_mint_pda() -> Pubkey {
    pda(&[SEED_STX_MINT]).0
}

pub fn stake_vault_pda() -> Pubkey {
    pda(&[SEED_STAKE_VAULT]).0
}

pub fn reserve_vault_pda() -> Pubkey {
    pda(&[SEED_RESERVE_VAULT]).0
}

pub fn user_stake_pda(user: &Pubkey) -> Pubkey {
    pda(&[SEED_USER_STAKE, user.as_ref()]).0
}

// ─────────────────────────────────────────────────────────────
// Transactions and state reads
// ─────────────────────────────────────────────────────────────

pub type TxResult = Result<TransactionMetadata, FailedTransactionMetadata>;

/// Signs and sends a transaction. `payer` always signs first,
/// `signers` are extra signers (a duplicate of payer is dropped).
/// The blockhash is expired after every send, so identical transactions
/// sent back to back are not rejected as duplicates.
pub fn send_ixs(svm: &mut LiteSVM, ixs: &[Instruction], payer: &Keypair, signers: &[&Keypair]) -> TxResult {
    let mut all: Vec<&Keypair> = vec![payer];
    all.extend(signers.iter().copied().filter(|s| s.pubkey() != payer.pubkey()));
    let tx = Transaction::new_signed_with_payer(ixs, Some(&payer.pubkey()), &all, svm.latest_blockhash());
    let res = svm.send_transaction(tx);

    // match res.clone() {
    //     Ok(logs) => println!("{:?}", logs),
    //     Err(e) => panic!("{:?}", e),
    // }

    svm.expire_blockhash();
    res
}

pub fn send_ix(svm: &mut LiteSVM, ix: Instruction, payer: &Keypair, signers: &[&Keypair]) -> TxResult {
    send_ixs(svm, &[ix], payer, signers)
}

/// Panics with program logs if the transaction failed. For steps that must succeed.
pub fn expect_ok(res: TxResult, what: &str) -> TransactionMetadata {
    match res {
        Ok(meta) => meta,
        Err(e) => panic!("{what} failed: {:?}\n{}", e.err, e.meta.pretty_logs()),
    }
}

/// Fetches and deserializes an anchor account (discriminator is checked).
pub fn fetch<T: AccountDeserialize>(svm: &LiteSVM, address: &Pubkey) -> T {
    let acc = svm
        .get_account(address)
        .unwrap_or_else(|| panic!("account {address} not found"));
    T::try_deserialize(&mut acc.data.as_slice())
        .unwrap_or_else(|e| panic!("failed to deserialize {address}: {e}"))
}

pub fn fetch_config(svm: &LiteSVM) -> ProtocolConfig {
    fetch(svm, &protocol_config_pda())
}

pub fn fetch_user_stake(svm: &LiteSVM, user: &Pubkey) -> UserStake {
    fetch(svm, &user_stake_pda(user))
}

/// Balance of a token account. Works for both SPL Token and Token-2022 (with extensions).
pub fn token_balance(svm: &LiteSVM, token_account: &Pubkey) -> u64 {
    let acc = svm
        .get_account(token_account)
        .unwrap_or_else(|| panic!("token account {token_account} not found"));
    StateWithExtensions::<TokenAccountState>::unpack(&acc.data)
        .unwrap_or_else(|e| panic!("token account {token_account}: {e:?}"))
        .base
        .amount
}

/// Associated token address for `owner` under the given token program.
pub fn ata(owner: &Pubkey, mint: &Pubkey, token_program: &Pubkey) -> Pubkey {
    spl_associated_token_account_interface::address::get_associated_token_address_with_program_id(
        owner,
        mint,
        token_program,
    )
}

/// Total supply of a mint. Works for both SPL Token and Token-2022.
pub fn mint_supply(svm: &LiteSVM, mint: &Pubkey) -> u64 {
    let acc = svm.get_account(mint).unwrap_or_else(|| panic!("mint {mint} not found"));
    StateWithExtensions::<MintState>::unpack(&acc.data)
        .unwrap_or_else(|e| panic!("mint {mint}: {e:?}"))
        .base
        .supply
}

// ─────────────────────────────────────────────────────────────
// Environment
// ─────────────────────────────────────────────────────────────

pub struct Env {
    pub svm: LiteSVM,
    /// Protocol admin, also the mint authority of token X.
    pub admin: Keypair,
    /// Token X that users stake.
    pub stake_mint: Pubkey,
    /// Owner program of `stake_mint`: [`TOKEN_PROGRAM_ID`] or [`TOKEN_2022_PROGRAM_ID`].
    pub token_program: Pubkey,
}

/// Starts LiteSVM with the program loaded and a funded admin. No mint yet.
pub fn base_svm() -> (LiteSVM, Keypair) {
    let mut svm = LiteSVM::new();
    let so = program_so_path();
    svm.add_program_from_file(PROGRAM_ID, &so)
        .unwrap_or_else(|e| panic!("load {so}: {e:?} (run `anchor build`)"));

    let admin = Keypair::new();
    svm.airdrop(&admin.pubkey(), 100 * LAMPORTS_PER_SOL).unwrap();
    (svm, admin)
}

/// Starts LiteSVM, loads the program, creates and funds the admin,
/// creates a classic SPL Token mint for token X (authority = admin).
/// The protocol is NOT initialized.
/// For a Token-2022 mint with a transfer fee see [`token2022::setup_with_transfer_fee`].
pub fn setup() -> Env {
    let (mut svm, admin) = base_svm();
    let stake_mint = CreateMint::new(&mut svm, &admin)
        .decimals(STAKE_MINT_DECIMALS)
        .send()
        .unwrap();

    Env { svm, admin, stake_mint, token_program: TOKEN_PROGRAM_ID }
}

/// `setup()` + `initialize` with default rates.
pub fn setup_initialized() -> Env {
    let mut env = setup();
    expect_ok(
        initialize_protocol_config(&mut env, DEFAULT_LIQUID_RATE_BPS, DEFAULT_LOCKED_RATE_BPS),
        "initialize",
    );
    env
}

impl Env {
    /// New user with SOL, a token X ATA and `amount` tokens on it.
    pub fn create_user(&mut self, amount: u64) -> (Keypair, Pubkey) {
        let user = Keypair::new();
        self.svm.airdrop(&user.pubkey(), 10 * LAMPORTS_PER_SOL).unwrap();
        let ata = self.create_ata(&user.pubkey(), &self.stake_mint.clone());
        if amount > 0 {
            self.mint_stake_token(&ata, amount);
        }
        (user, ata)
    }

    /// Creates the ATA of `owner` for `mint` under `env.token_program` (admin pays).
    pub fn create_ata(&mut self, owner: &Pubkey, mint: &Pubkey) -> Pubkey {
        let ix = spl_associated_token_account_interface::instruction::create_associated_token_account(
            &self.admin.pubkey(),
            owner,
            mint,
            &self.token_program,
        );
        expect_ok(send_ix(&mut self.svm, ix, &self.admin, &[]), "create ATA");
        ata(owner, mint, &self.token_program)
    }

    /// Creates the ATA of `owner` for `mint` if it does not exist yet (admin pays).
    pub fn ensure_ata(&mut self, owner: &Pubkey, mint: &Pubkey) -> Pubkey {
        let ix = spl_associated_token_account_interface::instruction::create_associated_token_account_idempotent(
            &self.admin.pubkey(),
            owner,
            mint,
            &self.token_program,
        );
        expect_ok(send_ix(&mut self.svm, ix, &self.admin, &[]), "create ATA (idempotent)");
        ata(owner, mint, &self.token_program)
    }

    /// Token X ATA of `owner`.
    pub fn token_ata(&self, owner: &Pubkey) -> Pubkey {
        ata(owner, &self.stake_mint, &self.token_program)
    }

    /// stX ATA of `owner`. The stX mint lives under the same token program as token X.
    pub fn stx_ata(&self, owner: &Pubkey) -> Pubkey {
        ata(owner, &stx_mint_pda(), &self.token_program)
    }

    /// Mints token X to any token account (admin is the mint authority).
    pub fn mint_stake_token(&mut self, destination: &Pubkey, amount: u64) {
        let ix = spl_token_2022_interface::instruction::mint_to(
            &self.token_program,
            &self.stake_mint,
            destination,
            &self.admin.pubkey(),
            &[],
            amount,
        )
        .unwrap();
        expect_ok(send_ix(&mut self.svm, ix, &self.admin, &[]), "mint_to");
    }
}

// ─────────────────────────────────────────────────────────────
// stake_flow instructions
// ─────────────────────────────────────────────────────────────

/// `initialize(liquid_reward_rate_bps, locked_reward_rate_bps)` signed by `env.admin`.
pub fn initialize_protocol_config(env: &mut Env, liquid_rate_bps: u64, locked_rate_bps: u64) -> TxResult {
    let ix = initialize_ix(
        &env.admin.pubkey(),
        &env.stake_mint,
        &env.token_program,
        liquid_rate_bps,
        locked_rate_bps,
    );
    send_ix(&mut env.svm, ix, &env.admin, &[])
}

/// Raw `initialize` instruction, so a PoC can use any admin/mint
/// or substitute accounts.
pub fn initialize_ix(
    admin: &Pubkey,
    stake_mint: &Pubkey,
    token_program: &Pubkey,
    liquid_rate_bps: u64,
    locked_rate_bps: u64,
) -> Instruction {
    anchor_ix(
        stake_flow::instruction::Initialize {
            liquid_reward_rate_bps: liquid_rate_bps,
            locked_reward_rate_bps: locked_rate_bps,
        },
        stake_flow::accounts::Initialize {
            protocol_config: to_anchor(&protocol_config_pda()),
            stake_token_mint: to_anchor(stake_mint),
            stx_mint: to_anchor(&stx_mint_pda()),
            stake_vault: to_anchor(&stake_vault_pda()),
            reserve_vault: to_anchor(&reserve_vault_pda()),
            admin: to_anchor(admin),
            token_program: to_anchor(token_program),
            system_program: anchor_lang::system_program::ID,
            rent: anchor_lang::solana_program::sysvar::rent::ID,
        },
    )
}

/// `stake_liquid(amount)` from `user`'s token X ATA; stX goes to `user`'s stX ATA,
/// which is created if missing.
pub fn stake_liquid(env: &mut Env, user: &Keypair, amount: u64) -> TxResult {
    let user_stx = env.ensure_ata(&user.pubkey(), &stx_mint_pda());
    let ix = stake_liquid_ix(
        &user.pubkey(),
        &env.stake_mint,
        &env.token_program,
        &env.token_ata(&user.pubkey()),
        &user_stx,
        amount,
    );
    send_ix(&mut env.svm, ix, user, &[])
}

/// Raw `stake_liquid` instruction with explicit token accounts.
pub fn stake_liquid_ix(
    user: &Pubkey,
    stake_mint: &Pubkey,
    token_program: &Pubkey,
    user_token_account: &Pubkey,
    user_stx_account: &Pubkey,
    amount: u64,
) -> Instruction {
    anchor_ix(
        stake_flow::instruction::StakeLiquid { amount },
        stake_flow::accounts::StakeLiquid {
            protocol_config: to_anchor(&protocol_config_pda()),
            stx_mint: to_anchor(&stx_mint_pda()),
            stake_token_mint: to_anchor(stake_mint),
            stake_vault: to_anchor(&stake_vault_pda()),
            user_token_account: to_anchor(user_token_account),
            user_stx_account: to_anchor(user_stx_account),
            user: to_anchor(user),
            token_program: to_anchor(token_program),
        },
    )
}

/// `unstake_liquid(stx_amount)`: burns stX from `user`'s stX ATA,
/// token X goes to `user`'s token X ATA.
pub fn unstake_liquid(env: &mut Env, user: &Keypair, stx_amount: u64) -> TxResult {
    let ix = unstake_liquid_ix(
        &user.pubkey(),
        &env.stake_mint,
        &env.token_program,
        &env.token_ata(&user.pubkey()),
        &env.stx_ata(&user.pubkey()),
        stx_amount,
    );
    send_ix(&mut env.svm, ix, user, &[])
}

/// Raw `unstake_liquid` instruction with explicit token accounts.
pub fn unstake_liquid_ix(
    user: &Pubkey,
    stake_mint: &Pubkey,
    token_program: &Pubkey,
    user_token_account: &Pubkey,
    user_stx_account: &Pubkey,
    stx_amount: u64,
) -> Instruction {
    anchor_ix(
        stake_flow::instruction::UnstakeLiquid { stx_amount },
        stake_flow::accounts::UnstakeLiquid {
            protocol_config: to_anchor(&protocol_config_pda()),
            stx_mint: to_anchor(&stx_mint_pda()),
            stake_token_mint: to_anchor(stake_mint),
            stake_vault: to_anchor(&stake_vault_pda()),
            user_token_account: to_anchor(user_token_account),
            user_stx_account: to_anchor(user_stx_account),
            user: to_anchor(user),
            token_program: to_anchor(token_program),
        },
    )
}

/// stX that `stake_liquid(amount)` would mint right now (mirrors the program's math).
pub fn preview_stake_liquid(svm: &LiteSVM, amount: u64) -> u64 {
    let total_staked = fetch_config(svm).total_staked;
    let supply = mint_supply(svm, &stx_mint_pda());
    if supply == 0 || total_staked == 0 {
        amount
    } else {
        (amount as u128 * supply as u128 / total_staked as u128) as u64
    }
}

/// Token X that `unstake_liquid(stx_amount)` would return right now (mirrors the program's math).
pub fn preview_unstake_liquid(svm: &LiteSVM, stx_amount: u64) -> u64 {
    let total_staked = fetch_config(svm).total_staked;
    let supply = mint_supply(svm, &stx_mint_pda());
    assert!(supply > 0, "no stX supply");
    (stx_amount as u128 * total_staked as u128 / supply as u128) as u64
}

/// `stake_locked(amount)` from `user`'s token X ATA. Creates `user_stake` PDA.
pub fn stake_locked(env: &mut Env, user: &Keypair, amount: u64) -> TxResult {
    let ix = anchor_ix(
        stake_flow::instruction::StakeLocked { amount },
        stake_flow::accounts::StakeLocked {
            protocol_config: to_anchor(&protocol_config_pda()),
            stake_token_mint: to_anchor(&env.stake_mint),
            stake_vault: to_anchor(&stake_vault_pda()),
            user_token_account: to_anchor(&env.token_ata(&user.pubkey())),
            user_stake: to_anchor(&user_stake_pda(&user.pubkey())),
            user: to_anchor(&user.pubkey()),
            token_program: to_anchor(&env.token_program),
            system_program: anchor_lang::system_program::ID,
        },
    );
    send_ix(&mut env.svm, ix, user, &[])
}

/// `unstake_locked()`: principal + rewards to `user`'s token X ATA, closes `user_stake`.
pub fn unstake_locked(env: &mut Env, user: &Keypair) -> TxResult {
    let ix = anchor_ix(
        stake_flow::instruction::UnstakeLocked {},
        stake_flow::accounts::UnstakeLocked {
            protocol_config: to_anchor(&protocol_config_pda()),
            stake_token_mint: to_anchor(&env.stake_mint),
            stake_vault: to_anchor(&stake_vault_pda()),
            user_token_account: to_anchor(&env.token_ata(&user.pubkey())),
            user_stake: to_anchor(&user_stake_pda(&user.pubkey())),
            user: to_anchor(&user.pubkey()),
            token_program: to_anchor(&env.token_program),
        },
    );
    send_ix(&mut env.svm, ix, user, &[])
}

/// `claim_rewards()`: pending rewards to `user`'s token X ATA.
pub fn claim_rewards(env: &mut Env, user: &Keypair) -> TxResult {
    let ix = anchor_ix(
        stake_flow::instruction::ClaimRewards {},
        stake_flow::accounts::ClaimRewards {
            protocol_config: to_anchor(&protocol_config_pda()),
            stake_token_mint: to_anchor(&env.stake_mint),
            stake_vault: to_anchor(&stake_vault_pda()),
            user_token_account: to_anchor(&env.token_ata(&user.pubkey())),
            user_stake: to_anchor(&user_stake_pda(&user.pubkey())),
            user: to_anchor(&user.pubkey()),
            token_program: to_anchor(&env.token_program),
        },
    );
    send_ix(&mut env.svm, ix, user, &[])
}

/// `set_liquidity_manager(new_manager)` signed by `env.admin`.
pub fn set_liquidity_manager(env: &mut Env, new_manager: &Pubkey) -> TxResult {
    let ix = anchor_ix(
        stake_flow::instruction::SetLiquidityManager { new_manager: to_anchor(new_manager) },
        stake_flow::accounts::AdminOnly {
            protocol_config: to_anchor(&protocol_config_pda()),
            admin: to_anchor(&env.admin.pubkey()),
        },
    );
    let admin = env.admin.insecure_clone();
    send_ix(&mut env.svm, ix, &admin, &[])
}

fn liquidity_manager_accounts(env: &Env, manager: &Pubkey) -> stake_flow::accounts::LiquidityManagerAction {
    stake_flow::accounts::LiquidityManagerAction {
        protocol_config: to_anchor(&protocol_config_pda()),
        stake_token_mint: to_anchor(&env.stake_mint),
        reserve_vault: to_anchor(&reserve_vault_pda()),
        manager_token_account: to_anchor(&env.token_ata(manager)),
        liquidity_manager: to_anchor(manager),
        token_program: to_anchor(&env.token_program),
    }
}

/// `withdraw_reserves(amount)`: reserve_vault -> `manager`'s token X ATA.
pub fn withdraw_reserves(env: &mut Env, manager: &Keypair, amount: u64) -> TxResult {
    let ix = anchor_ix(
        stake_flow::instruction::WithdrawReserves { amount },
        liquidity_manager_accounts(env, &manager.pubkey()),
    );
    send_ix(&mut env.svm, ix, manager, &[])
}

/// `deposit_yield(amount)`: `manager`'s token X ATA -> reserve_vault.
pub fn deposit_yield(env: &mut Env, manager: &Keypair, amount: u64) -> TxResult {
    let ix = anchor_ix(
        stake_flow::instruction::DepositYield { amount },
        liquidity_manager_accounts(env, &manager.pubkey()),
    );
    send_ix(&mut env.svm, ix, manager, &[])
}

/// `rebalance_pools(amount, from_stake_to_reserve)` signed by `manager`.
pub fn rebalance_pools(env: &mut Env, manager: &Keypair, amount: u64, from_stake_to_reserve: bool) -> TxResult {
    let ix = anchor_ix(
        stake_flow::instruction::RebalancePools { amount, from_stake_to_reserve },
        stake_flow::accounts::RebalancePools {
            protocol_config: to_anchor(&protocol_config_pda()),
            stake_token_mint: to_anchor(&env.stake_mint),
            stake_vault: to_anchor(&stake_vault_pda()),
            reserve_vault: to_anchor(&reserve_vault_pda()),
            liquidity_manager: to_anchor(&manager.pubkey()),
            token_program: to_anchor(&env.token_program),
        },
    );
    send_ix(&mut env.svm, ix, manager, &[])
}

/// `partial_unstake(unstake_amount)` to `user`'s token X ATA.
pub fn partial_unstake(env: &mut Env, user: &Keypair, unstake_amount: u64) -> TxResult {
    let ix = anchor_ix(
        stake_flow::instruction::PartialUnstake { unstake_amount },
        stake_flow::accounts::PartialUnstake {
            protocol_config: to_anchor(&protocol_config_pda()),
            stake_token_mint: to_anchor(&env.stake_mint),
            stake_vault: to_anchor(&stake_vault_pda()),
            user_token_account: to_anchor(&env.token_ata(&user.pubkey())),
            user_stake: to_anchor(&user_stake_pda(&user.pubkey())),
            user: to_anchor(&user.pubkey()),
            token_program: to_anchor(&env.token_program),
        },
    );
    send_ix(&mut env.svm, ix, user, &[])
}

/// `update_reward_rates(liquid, locked)` signed by `env.admin` (admin may act as operator).
pub fn update_reward_rates(env: &mut Env, liquid_bps: u64, locked_bps: u64) -> TxResult {
    let ix = anchor_ix(
        stake_flow::instruction::UpdateRewardRates {
            new_liquid_rate_bps: liquid_bps,
            new_locked_rate_bps: locked_bps,
        },
        stake_flow::accounts::OperatorOnly {
            protocol_config: to_anchor(&protocol_config_pda()),
            authority: to_anchor(&env.admin.pubkey()),
        },
    );
    let admin = env.admin.insecure_clone();
    send_ix(&mut env.svm, ix, &admin, &[])
}

/// Moves `Clock::unix_timestamp` forward by `seconds`.
pub fn warp_seconds(svm: &mut LiteSVM, seconds: i64) {
    let mut clock = svm.get_sysvar::<solana_clock::Clock>();
    clock.unix_timestamp += seconds;
    svm.set_sysvar::<solana_clock::Clock>(&clock);
}

/// Burns `amount` stX straight through the token program, bypassing stake_flow.
pub fn burn_stx_directly(env: &mut Env, owner: &Keypair, amount: u64) -> TxResult {
    let ix = spl_token_2022_interface::instruction::burn(
        &env.token_program,
        &env.stx_ata(&owner.pubkey()),
        &stx_mint_pda(),
        &owner.pubkey(),
        &[],
        amount,
    )
    .unwrap();
    send_ix(&mut env.svm, ix, owner, &[])
}

/// Custom error code of a failed stake_flow transaction (`Custom(n)` of the first failing ix).
pub fn custom_error(res: &TxResult) -> Option<u32> {
    use solana_sdk::{instruction::InstructionError, transaction::TransactionError};
    match res {
        Err(e) => match &e.err {
            TransactionError::InstructionError(_, InstructionError::Custom(n)) => Some(*n),
            _ => None,
        },
        Ok(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_works() {
        let env = setup_initialized();
        let cfg = fetch_config(&env.svm);

        assert_eq!(from_anchor(&cfg.admin), env.admin.pubkey());
        assert_eq!(from_anchor(&cfg.operator), env.admin.pubkey());
        assert_eq!(from_anchor(&cfg.liquidity_manager), env.admin.pubkey());
        assert_eq!(from_anchor(&cfg.stake_token_mint), env.stake_mint);
        assert_eq!(from_anchor(&cfg.stx_mint), stx_mint_pda());
        assert_eq!(from_anchor(&cfg.stake_vault), stake_vault_pda());
        assert_eq!(from_anchor(&cfg.reserve_vault), reserve_vault_pda());
        assert_eq!(cfg.liquid_reward_rate_bps, DEFAULT_LIQUID_RATE_BPS);
        assert_eq!(cfg.locked_reward_rate_bps, DEFAULT_LOCKED_RATE_BPS);
        assert!(!cfg.is_paused);
        assert_eq!(token_balance(&env.svm, &stake_vault_pda()), 0);
    }

    #[test]
    fn initialize_twice_fails() {
        let mut env = setup_initialized();
        assert!(initialize_protocol_config(&mut env, 0, 0).is_err());
    }

    #[test]
    #[ignore = "original .so: StakeLiquid/UnstakeLiquid try_accounts overflow the 4 KiB stack -> PrivilegeEscalation; run with STAKE_FLOW_SO=<patched build>"]
    fn stake_and_unstake_liquid_roundtrip() {
        let mut env = setup_initialized();
        let (alice, alice_ata) = env.create_user(1_000 * ONE_TOKEN);
        let amount = 100 * ONE_TOKEN;

        let expected_stx = preview_stake_liquid(&env.svm, amount);
        expect_ok(stake_liquid(&mut env, &alice, amount), "stake_liquid");

        let alice_stx = env.stx_ata(&alice.pubkey());
        assert_eq!(token_balance(&env.svm, &alice_stx), expected_stx);
        assert_eq!(token_balance(&env.svm, &alice_ata), 900 * ONE_TOKEN);
        assert_eq!(token_balance(&env.svm, &stake_vault_pda()), amount);
        assert_eq!(fetch_config(&env.svm).total_staked, amount);

        let expected_out = preview_unstake_liquid(&env.svm, expected_stx);
        expect_ok(unstake_liquid(&mut env, &alice, expected_stx), "unstake_liquid");

        assert_eq!(token_balance(&env.svm, &alice_stx), 0);
        assert_eq!(token_balance(&env.svm, &alice_ata), 900 * ONE_TOKEN + expected_out);
        assert_eq!(fetch_config(&env.svm).total_staked, 0);
        assert_eq!(mint_supply(&env.svm, &stx_mint_pda()), 0);
    }

    #[test]
    #[ignore = "original .so: StakeLiquid/UnstakeLiquid try_accounts overflow the 4 KiB stack -> PrivilegeEscalation; run with STAKE_FLOW_SO=<patched build>"]
    fn stake_liquid_twice_reuses_stx_ata() {
        let mut env = setup_initialized();
        let (alice, _) = env.create_user(10 * ONE_TOKEN);
        expect_ok(stake_liquid(&mut env, &alice, ONE_TOKEN), "stake 1");
        expect_ok(stake_liquid(&mut env, &alice, ONE_TOKEN), "stake 2");
        assert_eq!(token_balance(&env.svm, &env.stx_ata(&alice.pubkey())), 2 * ONE_TOKEN);
    }
}
