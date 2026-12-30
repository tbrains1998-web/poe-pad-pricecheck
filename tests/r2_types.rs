//! Round 2 (B28): the RateLimited error text matches the popup and README ("trade busy, try again in N s").
use poe_pad_pricecheck::types::AppError;

#[test]
fn rate_limited_text_matches_popup() {
    assert_eq!(AppError::RateLimited { wait_secs: 12 }.to_string(), "trade busy, try again in 12 s");
}
