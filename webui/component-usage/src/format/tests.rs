use super::*;
#[test]
fn usage_labels_preserve_unknown_zero_and_partial_observations() {
    assert_eq!(count(None), "Unknown");
    assert_eq!(count(Some(0)), "0");
    assert_eq!(count(Some(1_234_567)), "1,234,567");
    assert_eq!(count(Some(u64::MAX)), "18,446,744,073,709,551,615");
    assert_eq!(
        observed(&ObservedCounter {
            known: Some(0),
            missing_intervals: 1
        }),
        "0 observed · partial"
    );
    assert_eq!(
        observed(&ObservedCounter {
            known: None,
            missing_intervals: 1
        }),
        "Unknown"
    );
}
#[test]
fn prices_and_allowance_percentages_keep_their_units_and_precision() {
    assert_eq!(money(1), "0.000001");
    assert_eq!(money(12_340_001), "12.340001");
    assert_eq!(percentage(4_201), "42.01%");
    assert_eq!(percentage(0), "0.00%");
    assert_eq!(percentage(10_500), "105.00%");
}
