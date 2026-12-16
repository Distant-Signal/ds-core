//! Names shared by the TRUST movement feed's producers and readers.

/// `ingest_freshness.source` the trust-consumer records after it applies a
/// batch of movements, at the `received_at` of the newest movement-stream
/// entry in it (the time the relay published it). The api reads the row to
/// show how fresh live train data is. `trust_consumer`'s row policy in
/// `db-grants.yaml` pins its write access to exactly this source.
pub const FRESHNESS_SOURCE: &str = "trust-movements";

#[cfg(test)]
mod tests {
    use super::*;

    /// The value `db-grants.yaml`'s `trust_consumer` row policy pins.
    #[test]
    fn freshness_source_matches_the_row_policy() {
        assert_eq!(FRESHNESS_SOURCE, "trust-movements");
    }
}
