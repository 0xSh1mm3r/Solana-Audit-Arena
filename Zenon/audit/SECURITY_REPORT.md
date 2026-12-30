## Zenon SECURITY REPORT

## L-01: Anyone can initialize market

**location:** `programs/zenon/src/instructions/market.rs:L34-42`

**description:** `init_market` allows anyone to initialize a new market,
even though this should be an admin-only action:

```rust
#[derive(Accounts)]
#[instruction(
    version: u16,
    market_data: MarketParams
)]
pub struct InitializeMarket<'info> {
    #[account(
        init,
        payer = payer,
        space = size_of::<Market>() + 8,
        seeds = [b"market".as_ref(), version.to_le_bytes().as_ref()],
        bump
    )]
    pub market: Account<'info, Market>,
    #[account(mut)]
    pub payer: Signer<'info>,
    pub system_program: Program<'info, System>,
    pub rent: Sysvar<'info, Rent>,
}
```

**impact:** anyone can create a new market, permanently occupying the chosen version

**recommendation:** verify that the signer is the admin account:

```rust
#[account]
pub struct Config {
    pub authority: Pubkey,
    pub bump: u8,
}

#[derive(Accounts)]
#[instruction(
    version: u16,
    market_data: MarketParams
)]
pub struct InitializeMarket<'info> {
    #[account(
        init,
        payer = payer,
        space = size_of::<Market>() + 8,
        seeds = [b"market".as_ref(), version.to_le_bytes().as_ref()],
        bump
    )]
    pub market: Account<'info, Market>,
    
    #[account(
        mut,
        address = config.authority
            @ TokenError::Unauthorized,    
    )]
    pub payer: Signer<'info>,
    
    // Fix
    #[account(
        seeds = [b"config"],
        bump  = config.bump,
    )]
    pub config: Account<'info, Config>,
    
    pub system_program: Program<'info, System>,
    pub rent: Sysvar<'info, Rent>,
}
```

## L-02: Unsafe arithmetic

**location:**

`programs/zenon/src/instructions/process_completed_curve.rs:L66-70`

`programs/zenon/src/instructions/buy.rs:L69`

`programs/zenon/src/instructions/sell.rs:L98-99`

**description:** the protocol uses raw `+=`, `-=` and `-` operators to update lamport balances
and to calculate `sold_amount`, while the rest of the code uses `checked_*` methods.

The workspace `Cargo.toml` sets `overflow-checks = true` for the release profile, so an overflow
does not wrap: the program panics and the transaction is reverted. The safety of these operations
therefore depends on a build setting rather than on the code itself.

**impact:** no direct loss of funds with the current build configuration. An overflow aborts the
transaction with a generic panic instead of a descriptive error. If `overflow-checks` were ever
removed, the same operations would silently wrap and could corrupt balances and curve state.

**recommendation:** use checked arithmetic and return an explicit error:

```rust
// buy.rs
let sold_amount = token_supply
    .checked_sub(bonding_curve.real_token_reserves)
    .ok_or(ProgramError::ArithmeticOverflow)?;

// Shared helpers for sell.rs and process_completed_curve.rs
fn debit_lamports(account: &AccountInfo, amount: u64) -> Result<()> {
    let mut lamports = account.try_borrow_mut_lamports()?;
    **lamports = lamports
        .checked_sub(amount)
        .ok_or(ProgramError::ArithmeticOverflow)?;
    Ok(())
}

fn credit_lamports(account: &AccountInfo, amount: u64) -> Result<()> {
    let mut lamports = account.try_borrow_mut_lamports()?;
    **lamports = lamports
        .checked_add(amount)
        .ok_or(ProgramError::ArithmeticOverflow)?;
    Ok(())
}
```
