// Minimal params module required by the #[cfg(test)] block in rs_encode.rs,
// which imports crate::params::Q.  Only Q is needed here; everything else
// in the original params.rs is rokoko-specific and unused by rs_encode.rs.
pub const Q: u64 = 274_877_906_837; // 2^38 - 107 (LaBRADOR ring modulus)
