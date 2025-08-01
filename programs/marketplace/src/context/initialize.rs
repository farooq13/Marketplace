use anchor_lang::prelude::*;
use anchor_spl::token::{Mint, Token};


use crate::state::Marketplace;

#[derive(Accounts)]
#[instruction(name: String)] // Allows access to instruction parameters in constraints
pub struct Initialize<'info> {
    #[account(mut)]
    pub admin: Signer<'info>,

    /// Main marketplace configuration account
    /// Stores admin pubkey, name, fee percentage, and bump seeds
    #[account(
        init,                                               // Create new account
        payer = admin,                                      // Admin pays rent
        seeds = [b"marketplace", name.as_str().as_bytes()], // Deterministic address based on name
        bump,                                               // Store bump seed for future use
        space = 8 + Marketplace::INIT_SPACE,               // 8 bytes discriminator + struct size
    )]
    pub marketplace: Account<'info, Marketplace>,

    /// Treasury account for collecting marketplace fees
    /// Uses SystemAccount since it only holds SOL
    #[account(
        seeds = [b"treasury", marketplace.key().as_ref()], // Derived from marketplace address
        bump,                                              // Store bump for signing later
    )]
    pub treasury: SystemAccount<'info>,

    /// Rewards token mint for marketplace incentives
    /// Creates a new SPL token that the marketplace controls
    #[account(
        init,                                    // Create new mint account
        payer = admin,                          // Admin pays rent
        seeds = [b"rewards", marketplace.key().as_ref()], // Derived from marketplace
        bump,                                   // Store bump for signing
        mint::decimals = 6,                     // 6 decimal places (like USDC)
        mint::authority = marketplace           // Marketplace can mint rewards tokens
    )]
    pub rewards_mint: Account<'info, Mint>,

    /// SPL Token program for creating the mint
    pub token_program: Program<'info, Token>,
    
    /// System program for creating accounts
    pub system_program: Program<'info, System>,
}

impl<'info> Initialize<'info> {
  pub fn init(&mut self, name: String, fee: u16, bumps: &InitializeBumps) -> Result<()> {
    
    self.marketplace.set_inner(Marketplace {
      admin: self.admin.key(),
      fee,
      bump: bumps.marketplace,
      treasury_bump: bumps.treasury,
      rewards_bump: bumps.rewards_mint,
      name,
    });
    
    Ok(())
  }
}
