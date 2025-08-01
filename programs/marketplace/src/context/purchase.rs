use anchor_lang::{prelude::*, system_program::{transfer, Transfer}};
use anchor_spl::{
    associated_token::AssociatedToken,
    token::{close_account, CloseAccount, mint_to, MintTo, transfer_checked, TransferChecked, Mint, TokenAccount, Token},
};

use crate::{Listing, Marketplace};


#[derive(Accounts)]
pub struct Purchase<'info> {
    #[account(mut)]
    pub buyer: Signer<'info>,

    /// The seller who listed the NFT
    /// Must be mutable to receive SOL payment and vault rent refund
    /// CHECK: Validated against listing.maker
    #[account(
        mut,
        constraint = seller.key() == listing.maker @ PurchaseError::InvalidSeller
    )]
    pub seller: SystemAccount<'info>,

    /// The marketplace configuration account
    /// Used to validate the listing and get fee information
    #[account(
        seeds = [b"marketplace", marketplace.name.as_str().as_bytes()],
        bump = marketplace.bump,
    )]
    pub marketplace: Account<'info, Marketplace>,

    /// The NFT mint being purchased
    /// Must match the listing's mint
    #[account(
        constraint = maker_mint.key() == listing.mint @ PurchaseError::InvalidMint
    )]
    pub maker_mint: Account<'info, Mint>,

    /// Buyer's associated token account for receiving the NFT
    /// Will be created if it doesn't exist
    #[account(
        init_if_needed,
        payer = buyer,
        associated_token::mint = maker_mint,
        associated_token::authority = buyer,
    )]
    pub buyer_ata: Account<'info, TokenAccount>,

    /// Vault holding the NFT (controlled by the listing PDA)
    /// Contains exactly 1 token that will be transferred to buyer
    #[account(
        mut,
        associated_token::mint = maker_mint,
        associated_token::authority = listing,
        constraint = vault.amount == 1 @ PurchaseError::InvalidVaultAmount,
    )]
    pub vault: Account<'info, TokenAccount>,

    /// The listing account containing price and seller information
    /// Will be closed after purchase to refund rent
    #[account(
        mut,
        close = seller, // Refund rent to seller
        seeds = [marketplace.key().as_ref(), maker_mint.key().as_ref()],
        bump = listing.bump,
    )]
    pub listing: Account<'info, Listing>,

    /// Marketplace rewards mint for giving buyer incentive tokens
    /// Controlled by the marketplace PDA
    #[account(
        seeds = [b"rewards", marketplace.key().as_ref()],
        bump = marketplace.rewards_bump,
        constraint = reward_mint.mint_authority == COption::Some(marketplace.key()) @ PurchaseError::InvalidRewardsMint,
    )]
    pub reward_mint: Account<'info, Mint>,

    /// Buyer's ATA for receiving rewards tokens
    /// Created if needed to hold marketplace rewards
    #[account(
        init_if_needed,
        payer = buyer,
        associated_token::mint = reward_mint,
        associated_token::authority = buyer,
    )]
    pub buyer_rewards_ata: Account<'info, TokenAccount>,

    /// Treasury account for collecting marketplace fees
    #[account(
        mut,
        seeds = [b"treasury", marketplace.key().as_ref()],
        bump = marketplace.treasury_bump,
    )]
    pub treasury: SystemAccount<'info>,

    /// Required programs for the transaction
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
    pub token_program: Program<'info, Token>,
}




impl<'info> Purchase<'info> {
    /// Transfer SOL from buyer to seller, minus marketplace fee
    /// 
    /// # Returns
    /// * `Result<()>` - Success or error
    pub fn send_sol(&mut self) -> Result<()> {
        let listing_price = self.listing.price;
        let fee_amount = (listing_price as u128)
            .checked_mul(self.marketplace.fee as u128)
            .unwrap()
            .checked_div(10000) // Convert basis points to percentage
            .unwrap() as u64;
        
        let seller_amount = listing_price.checked_sub(fee_amount).unwrap();

        // Transfer fee to marketplace treasury
        if fee_amount > 0 {
            let fee_transfer_accounts = Transfer {
                from: self.buyer.to_account_info(),
                to: self.treasury.to_account_info(),
            };
            let fee_cpi_context = CpiContext::new(
                self.system_program.to_account_info(),
                fee_transfer_accounts,
            );
            transfer(fee_cpi_context, fee_amount)?;
        }

        // Transfer remaining amount to seller
        let seller_transfer_accounts = Transfer {
            from: self.buyer.to_account_info(),
            to: self.seller.to_account_info(),
        };
        let seller_cpi_context = CpiContext::new(
            self.system_program.to_account_info(),
            seller_transfer_accounts,
        );
        transfer(seller_cpi_context, seller_amount)?;

        msg!("Transferred {} SOL to seller, {} SOL fee to treasury", seller_amount, fee_amount);
        Ok(())
    }

    /// Transfer the NFT from vault to buyer's token account
    /// 
    /// # Returns
    /// * `Result<()>` - Success or error
    pub fn receive_nft(&mut self) -> Result<()> {
        let cpi_accounts = TransferChecked {
            from: self.vault.to_account_info(),
            mint: self.maker_mint.to_account_info(),
            to: self.buyer_ata.to_account_info(),
            authority: self.listing.to_account_info(),
        };

        // Use listing's seeds for signing the transfer
        let marketplace_key = self.marketplace.key();
        let mint_key = self.maker_mint.key();
        let seeds = &[
            marketplace_key.as_ref(),
            mint_key.as_ref(),
            &[self.listing.bump],
        ];
        let signer_seeds = &[&seeds[..]];

        let cpi_context = CpiContext::new_with_signer(
            self.token_program.to_account_info(),
            cpi_accounts,
            signer_seeds,
        );

        // Transfer exactly 1 NFT (amount=1, decimals=0 for NFTs)
        transfer_checked(cpi_context, 1, 0)?;
        
        msg!("Transferred NFT to buyer");
        Ok(())
    }

    /// Mint rewards tokens to buyer as purchase incentive
    /// 
    /// # Returns
    /// * `Result<()>` - Success or error
    pub fn receive_rewards(&mut self) -> Result<()> {
        // Calculate reward amount based on purchase price
        // Give 1 reward token per 0.1 SOL spent (10 rewards per SOL)
        let reward_amount = self.listing.price
            .checked_div(100_000_000) // Convert lamports to SOL (divide by 10^9, then multiply by 10 for rewards)
            .unwrap_or(1) // Minimum 1 reward token
            .max(1); // Ensure at least 1 token

        let cpi_accounts = MintTo {
            mint: self.reward_mint.to_account_info(),
            to: self.buyer_rewards_ata.to_account_info(),
            authority: self.marketplace.to_account_info(),
        };

        // Use marketplace seeds for signing the mint
        let seeds = &[
            b"marketplace",
            self.marketplace.name.as_str().as_bytes(),
            &[self.marketplace.bump],
        ];
        let signer_seeds = &[&seeds[..]];

        let cpi_context = CpiContext::new_with_signer(
            self.token_program.to_account_info(),
            cpi_accounts,
            signer_seeds,
        );

        mint_to(cpi_context, reward_amount)?;
        
        msg!("Minted {} reward tokens to buyer", reward_amount);
        Ok(())
    }

    /// Close the vault account and refund rent to seller
    /// 
    /// # Returns
    /// * `Result<()>` - Success or error
    pub fn close_mint_vault(&mut self) -> Result<()> {
        let cpi_accounts = CloseAccount {
            account: self.vault.to_account_info(),
            destination: self.seller.to_account_info(),
            authority: self.listing.to_account_info(),
        };

        // Use listing's seeds for signing the close
        let marketplace_key = self.marketplace.key();
        let mint_key = self.maker_mint.key();
        let seeds = &[
            marketplace_key.as_ref(),
            mint_key.as_ref(),
            &[self.listing.bump],
        ];
        let signer_seeds = &[&seeds[..]];

        let cpi_context = CpiContext::new_with_signer(
            self.token_program.to_account_info(),
            cpi_accounts,
            signer_seeds,
        );

        close_account(cpi_context)?;
        
        msg!("Closed vault account, refunded rent to seller");
        Ok(())
    }
}

/// Custom error types for purchase operations
#[error_code]
pub enum PurchaseError {
    #[msg("Invalid seller - must match listing maker")]
    InvalidSeller,
    #[msg("Invalid mint - must match listing mint")]
    InvalidMint,
    #[msg("Invalid vault amount - must contain exactly 1 token")]
    InvalidVaultAmount,
    #[msg("Invalid rewards mint authority")]
    InvalidRewardsMint,
}

/// Event emitted when a purchase is completed
#[event]
pub struct PurchaseCompleted {
    pub buyer: Pubkey,
    pub seller: Pubkey,
    pub mint: Pubkey,
    pub price: u64,
    pub marketplace_fee: u64,
    pub rewards_earned: u64,
}