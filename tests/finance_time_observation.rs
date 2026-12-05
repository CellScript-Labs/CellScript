#[path = "../examples/finance_client/time_observation.rs"]
mod time_observation;

use ckb_types::core::{EpochNumberWithFraction, HeaderBuilder, TransactionBuilder};
use time_observation::{
    wallet_deadline_status, InputLowerBound, ReferencedHeader, SinceMetric, TimeObservationError, WalletDeadlineStatus,
};

#[test]
fn decodes_six_wire_domains_and_preserves_the_zero_epoch_increment() {
    let epoch = EpochNumberWithFraction::new(17, 2, 10);
    for (tag, metric, payload) in [
        (0, SinceMetric::BlockNumber(12_345), 12_345),
        (0x2000_0000_0000_0000, SinceMetric::EpochFraction(epoch), epoch.full_value()),
        (0x4000_0000_0000_0000, SinceMetric::TimestampSeconds(1_700_000_001), 1_700_000_001),
    ] {
        assert_eq!(InputLowerBound::decode(tag | payload), Ok(InputLowerBound::Absolute(metric)));
        assert_eq!(InputLowerBound::decode(0x8000_0000_0000_0000 | tag | payload), Ok(InputLowerBound::Relative(metric)));
    }
    assert_eq!(InputLowerBound::decode(0), Ok(InputLowerBound::Disabled));
    assert_eq!(
        InputLowerBound::decode(0xa000_0000_0000_0002),
        Ok(InputLowerBound::Relative(SinceMetric::EpochFraction(EpochNumberWithFraction::from_full_value_unchecked(2))))
    );
}

#[test]
fn rejects_reserved_bits_malformed_epoch_fractions_and_unrepresentable_milliseconds() {
    let timestamp_limit = u64::MAX / 1_000;
    for raw in [
        0x0100_0000_0000_0000,
        0x6000_0000_0000_0000,
        0x2000_0000_0100_0001,
        0xa000_0100_0100_0001,
        0x4000_0000_0000_0000 | (timestamp_limit + 1),
    ] {
        assert_eq!(InputLowerBound::decode(raw), Err(TimeObservationError::InvalidSince));
    }
    assert_eq!(
        InputLowerBound::decode(0x4000_0000_0000_0000 | timestamp_limit),
        Ok(InputLowerBound::Absolute(SinceMetric::TimestampSeconds(timestamp_limit)))
    );
}

#[test]
fn the_same_header_dependency_remains_historical_when_the_wallet_timer_expires() {
    let earlier =
        HeaderBuilder::default().number(5u64).epoch(EpochNumberWithFraction::new(0, 5, 10)).timestamp(1_700_000_000_000u64).build();
    let later = HeaderBuilder::default()
        .number(6u64)
        .epoch(EpochNumberWithFraction::new(0, 6, 10))
        .timestamp(1_700_000_030_000u64)
        .parent_hash(earlier.hash())
        .build();
    let tx = TransactionBuilder::default().header_dep(earlier.hash()).header_dep(later.hash()).build();
    let earlier_observation = ReferencedHeader::from_dependency(&tx, 0, &earlier).unwrap();
    assert_eq!(earlier_observation.hash, earlier.hash());
    assert_eq!(earlier_observation.block_number, 5);
    assert_eq!(earlier_observation.timestamp_millis, 1_700_000_000_000);
    assert_eq!(ReferencedHeader::from_dependency(&tx, 0, &later), Err(TimeObservationError::HeaderHashMismatch));
    assert_eq!(ReferencedHeader::from_dependency(&tx, 1, &earlier), Err(TimeObservationError::HeaderHashMismatch));
    assert_eq!(ReferencedHeader::from_dependency(&tx, 2, &earlier), Err(TimeObservationError::MissingHeaderDep));
    let deadline = 1_700_000_010_000;
    assert_eq!(wallet_deadline_status(deadline - 1, deadline), WalletDeadlineStatus::Active);
    assert_eq!(wallet_deadline_status(deadline, deadline), WalletDeadlineStatus::Expired);
    assert_eq!(wallet_deadline_status(deadline + 1, deadline), WalletDeadlineStatus::Expired);
    assert_eq!(ReferencedHeader::from_dependency(&tx, 0, &earlier).unwrap(), earlier_observation);
}
