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

/// A wallet-owned cutoff for signing or sending. The caller samples its
/// local clock immediately before each effect.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WalletDeadline {
    cutoff_millis: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WalletDeadlineExpired {
    pub now_millis: u64,
    pub cutoff_millis: u64,
}

impl std::fmt::Display for WalletDeadlineExpired {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "wallet cutoff {} reached at {} Unix milliseconds", self.cutoff_millis, self.now_millis)
    }
}

impl std::error::Error for WalletDeadlineExpired {}

impl WalletDeadline {
    pub fn from_unix_millis(cutoff_millis: u64) -> Self {
        Self { cutoff_millis }
    }

    pub fn run_at<T, E: From<WalletDeadlineExpired>>(self, now_millis: u64, effect: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
        if wallet_deadline_status(now_millis, self.cutoff_millis) == WalletDeadlineStatus::Expired {
            return Err(WalletDeadlineExpired { now_millis, cutoff_millis: self.cutoff_millis }.into());
        }
        effect()
    }
}

#[cfg(test)]
mod deadline_tests {
    use super::*;

    #[test]
    fn cutoff_includes_the_boundary_and_skips_the_effect() {
        let deadline = WalletDeadline::from_unix_millis(10);
        assert_eq!(deadline.run_at(9, || Ok::<_, WalletDeadlineExpired>(42)), Ok(42));
        for now in [10, 11] {
            let result = deadline.run_at::<(), WalletDeadlineExpired>(now, || panic!("expired effect was invoked"));
            assert_eq!(result, Err(WalletDeadlineExpired { now_millis: now, cutoff_millis: 10 }));
        }
    }
}
