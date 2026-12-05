//! Describes the temporal evidence carried by a transaction and by the wallet.

use ckb_sdk::types::{Since, SinceType};
use ckb_types::{
    core::{EpochNumberWithFraction, HeaderView, TransactionView},
    packed::Byte32,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SinceMetric {
    BlockNumber(u64),
    EpochFraction(EpochNumberWithFraction),
    TimestampSeconds(u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputLowerBound {
    Disabled,
    Absolute(SinceMetric),
    Relative(SinceMetric),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TimeObservationError {
    InvalidSince,
    MissingHeaderDep,
    HeaderHashMismatch,
}

impl InputLowerBound {
    /// Interpret the wire field. CKB evaluates its maturity in the chain context.
    pub fn decode(raw: u64) -> Result<Self, TimeObservationError> {
        if raw == 0 {
            return Ok(Self::Disabled);
        }
        let since = Since::from_raw_value(raw);
        let invalid = TimeObservationError::InvalidSince;
        if !since.flags_is_valid() {
            return Err(invalid);
        }
        let (kind, value) = since.extract_metric().ok_or(invalid)?;
        let metric = match kind {
            SinceType::BlockNumber => SinceMetric::BlockNumber(value),
            SinceType::EpochNumberWithFraction => {
                let epoch = EpochNumberWithFraction::from_full_value_unchecked(value);
                if !epoch.is_well_formed_increment() {
                    return Err(invalid);
                }
                SinceMetric::EpochFraction(epoch)
            }
            SinceType::Timestamp => {
                value.checked_mul(1_000).ok_or(invalid)?;
                SinceMetric::TimestampSeconds(value)
            }
        };
        Ok(if since.is_absolute() { Self::Absolute(metric) } else { Self::Relative(metric) })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReferencedHeader {
    pub hash: Byte32,
    pub block_number: u64,
    pub epoch: EpochNumberWithFraction,
    pub timestamp_millis: u64,
}

impl ReferencedHeader {
    /// Bind the supplied header bytes to the requested transaction dependency.
    /// The caller obtains canonical-chain membership from its chain source.
    pub fn from_dependency(tx: &TransactionView, index: usize, header: &HeaderView) -> Result<Self, TimeObservationError> {
        let expected = tx.header_deps().get(index).ok_or(TimeObservationError::MissingHeaderDep)?;
        let hash = header.data().calc_header_hash();
        if expected != hash {
            return Err(TimeObservationError::HeaderHashMismatch);
        }
        Ok(Self { hash, block_number: header.number(), epoch: header.epoch(), timestamp_millis: header.timestamp() })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WalletDeadlineStatus {
    Active,
    Expired,
}

/// Apply the wallet's inclusive cutoff to its own clock, in Unix milliseconds.
pub fn wallet_deadline_status(now_millis: u64, expires_at_millis: u64) -> WalletDeadlineStatus {
    if now_millis < expires_at_millis {
        WalletDeadlineStatus::Active
    } else {
        WalletDeadlineStatus::Expired
    }
}
