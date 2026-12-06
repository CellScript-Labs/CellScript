//! Off-chain fee splits and liability balances for a quoted swap.

use super::quote::{FEE_DENOMINATOR, MAX_AMOUNT};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeeMode {
    Fixed { bps: u16 },
    Bounded { current_bps: u16, maximum_bps: u16 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Schedule {
    pub mode: FeeMode,
    pub protocol_share_bps: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtensionAdjustment {
    None,
    Charge(u128),
    Rebate(u128),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeeQuote {
    pub effective_bps: u16,
    pub gross_debit: u128,
    pub net_input: u128,
    pub lp: u128,
    pub protocol: u128,
    pub extension: ExtensionAdjustment,
    pub unused_input: u128,
}

impl FeeQuote {
    /// Rebate is a separate payment, after the gross debit.
    pub fn wallet_delta(&self) -> Result<i128, FeeError> {
        let rebate = match self.extension {
            ExtensionAdjustment::Rebate(value) => value,
            _ => 0,
        };
        let credit = i128::try_from(rebate).map_err(|_| FeeError::Overflow)?;
        let debit = i128::try_from(self.gross_debit).map_err(|_| FeeError::Overflow)?;
        Ok(credit - debit)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeeError {
    Rate,
    OverrideOnFixed,
    Amount,
    FeeConsumesInput,
    GrossCap { maximum: u128, required: u128 },
    Overflow,
    InsufficientLiability,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConstantProductFeeSplit {
    /// The rational input to the pricing equation over FEE_DENOMINATOR.
    pub priced_input_numerator: u128,
    pub whole_fee: u128,
    pub protocol_credit: u128,
    pub reserve_credit: u128,
}

/// Route a share of a constant-product trade's whole-unit fee into a
/// separate treasury while retaining rational pricing precision.
pub fn split_constant_product_fee(gross: u128, fee_bps: u64, share_bps: u64) -> Result<ConstantProductFeeSplit, FeeError> {
    let rate = u128::from(fee_bps);
    let share = u128::from(share_bps);
    if rate > FEE_DENOMINATOR || share > FEE_DENOMINATOR {
        return Err(FeeError::Rate);
    }
    if rate == FEE_DENOMINATOR {
        return Err(FeeError::FeeConsumesInput);
    }
    if gross == 0 || gross > MAX_AMOUNT {
        return Err(FeeError::Amount);
    }
    let whole_fee = gross * rate / FEE_DENOMINATOR;
    let protocol_credit = whole_fee * share / FEE_DENOMINATOR;
    Ok(ConstantProductFeeSplit {
        priced_input_numerator: gross * (FEE_DENOMINATOR - rate),
        whole_fee,
        protocol_credit,
        reserve_credit: gross - protocol_credit,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtensionSettlement {
    pub upfront_debit: u128,
    pub rebate: u128,
    pub witness: [u8; 32],
}

/// Bind the sold-asset adjustment and the trader's aggregate input cap to
/// `WitnessArgs.output_type` of the continuing ExtensionState input.
pub fn constant_product_extension_settlement(
    gross: u128,
    maximum_wallet_debit: u128,
    adjustment: ExtensionAdjustment,
) -> Result<ExtensionSettlement, FeeError> {
    if gross == 0 || gross > MAX_AMOUNT || maximum_wallet_debit > MAX_AMOUNT {
        return Err(FeeError::Amount);
    }
    let (kind, amount, charge, rebate): (u64, u128, u128, u128) = match adjustment {
        ExtensionAdjustment::None => (0, 0, 0, 0),
        ExtensionAdjustment::Charge(amount) if (1..=MAX_AMOUNT).contains(&amount) => (1, amount, amount, 0),
        ExtensionAdjustment::Rebate(amount) if (1..=MAX_AMOUNT).contains(&amount) => (2, amount, 0, amount),
        _ => return Err(FeeError::Amount),
    };
    let upfront_debit = gross + charge;
    if upfront_debit > maximum_wallet_debit {
        return Err(FeeError::GrossCap { maximum: maximum_wallet_debit, required: upfront_debit });
    }
    let mut witness = [0; 32];
    witness[..8].copy_from_slice(b"CSEXT1\0\0");
    witness[8..16].copy_from_slice(&kind.to_le_bytes());
    witness[16..24].copy_from_slice(&(amount as u64).to_le_bytes());
    witness[24..].copy_from_slice(&(maximum_wallet_debit as u64).to_le_bytes());
    Ok(ExtensionSettlement { upfront_debit, rebate, witness })
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Liabilities {
    pub lp: u128,
    pub protocol: u128,
    pub extension: u128,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bucket {
    Lp,
    Protocol,
    Extension,
}

impl Liabilities {
    pub fn after_swap(self, fee: FeeQuote) -> Result<Self, FeeError> {
        let extension = match fee.extension {
            ExtensionAdjustment::None => self.extension,
            ExtensionAdjustment::Charge(amount) => self.extension.checked_add(amount).ok_or(FeeError::Overflow)?,
            ExtensionAdjustment::Rebate(amount) => self.extension.checked_sub(amount).ok_or(FeeError::InsufficientLiability)?,
        };
        Ok(Self {
            lp: self.lp.checked_add(fee.lp).ok_or(FeeError::Overflow)?,
            protocol: self.protocol.checked_add(fee.protocol).ok_or(FeeError::Overflow)?,
            extension,
        })
    }

    pub fn after_collection(mut self, bucket: Bucket, amount: u128) -> Result<Self, FeeError> {
        let balance = match bucket {
            Bucket::Lp => &mut self.lp,
            Bucket::Protocol => &mut self.protocol,
            Bucket::Extension => &mut self.extension,
        };
        *balance = balance.checked_sub(amount).ok_or(FeeError::InsufficientLiability)?;
        Ok(self)
    }
}

impl Schedule {
    fn effective_bps(self, chosen_bps: Option<u16>) -> Result<u16, FeeError> {
        if u128::from(self.protocol_share_bps) > FEE_DENOMINATOR {
            return Err(FeeError::Rate);
        }
        match self.mode {
            FeeMode::Fixed { bps } => {
                if chosen_bps.is_some() {
                    return Err(FeeError::OverrideOnFixed);
                }
                if u128::from(bps) > FEE_DENOMINATOR {
                    return Err(FeeError::Rate);
                }
                Ok(bps)
            }
            FeeMode::Bounded { current_bps, maximum_bps } => {
                let rate = chosen_bps.unwrap_or(current_bps);
                if u128::from(maximum_bps) > FEE_DENOMINATOR || current_bps > maximum_bps || rate > maximum_bps {
                    return Err(FeeError::Rate);
                }
                Ok(rate)
            }
        }
    }

    /// Price the net input available within a maximum gross budget.
    pub fn for_gross_budget(
        self,
        gross_cap: u128,
        chosen_bps: Option<u16>,
        extension: ExtensionAdjustment,
    ) -> Result<FeeQuote, FeeError> {
        let charge = extension_charge(extension)?;
        let bps = self.effective_bps(chosen_bps)?;
        if gross_cap > MAX_AMOUNT || gross_cap == 0 {
            return Err(FeeError::Amount);
        }
        let swap_budget = gross_cap.checked_sub(charge).ok_or(FeeError::FeeConsumesInput)?;
        let retained = FEE_DENOMINATOR - u128::from(bps);
        let net = swap_budget * retained / FEE_DENOMINATOR;
        self.split(net, gross_cap, bps, charge, extension)
    }

    /// Price the minimum gross input for a specified amount entering the swap.
    pub fn for_required_net(
        self,
        net: u128,
        gross_cap: u128,
        chosen_bps: Option<u16>,
        extension: ExtensionAdjustment,
    ) -> Result<FeeQuote, FeeError> {
        let charge = extension_charge(extension)?;
        let bps = self.effective_bps(chosen_bps)?;
        if net > MAX_AMOUNT || gross_cap > MAX_AMOUNT || net == 0 || gross_cap == 0 {
            return Err(FeeError::Amount);
        }
        self.split(net, gross_cap, bps, charge, extension)
    }

    fn split(self, net: u128, gross_cap: u128, bps: u16, charge: u128, extension: ExtensionAdjustment) -> Result<FeeQuote, FeeError> {
        let retained = FEE_DENOMINATOR - u128::from(bps);
        if net == 0 || retained == 0 {
            return Err(FeeError::FeeConsumesInput);
        }
        let base_gross = (net * FEE_DENOMINATOR).div_ceil(retained);
        let gross_debit = base_gross + charge;
        let unused_input =
            gross_cap.checked_sub(gross_debit).ok_or(FeeError::GrossCap { maximum: gross_cap, required: gross_debit })?;
        let fee = base_gross - net;
        let protocol = fee * u128::from(self.protocol_share_bps) / FEE_DENOMINATOR;
        Ok(FeeQuote { effective_bps: bps, gross_debit, net_input: net, lp: fee - protocol, protocol, extension, unused_input })
    }
}

fn extension_charge(adjustment: ExtensionAdjustment) -> Result<u128, FeeError> {
    match adjustment {
        ExtensionAdjustment::None => Ok(0),
        ExtensionAdjustment::Charge(amount) if amount <= MAX_AMOUNT => Ok(amount),
        ExtensionAdjustment::Rebate(amount) if amount <= MAX_AMOUNT => Ok(0),
        _ => Err(FeeError::Amount),
    }
}
