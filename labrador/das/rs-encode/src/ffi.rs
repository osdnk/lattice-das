use crate::rs_encode::RsCode;

pub const Q: u64 = 274_877_906_837; // 2^38 - 107 (LaBRADOR ring modulus)

/// Initialise thread-local NTT caches. Safe to call multiple times.
/// Forces the one-time RNS prime search to happen on the caller's thread.
#[no_mangle]
pub extern "C" fn das_init() {
    let _ = RsCode::<Q>::max_symbol();
}

/// RS-encode a data table.
///
/// - `out`  : caller-allocated buffer of `rows * l` u64 values
/// - `data` : input buffer of `rows * m` u64 values, each < Q
/// - `rows` : number of data rows (>= 1)
/// - `m`    : number of data columns (pre-encoding)
/// - `l`    : number of codeword columns (l = 2*m for rate-1/2)
///
/// Returns 0 on success, -1 if parameters are invalid.
#[no_mangle]
pub extern "C" fn das_encode_table(
    out: *mut u64,
    data: *const u64,
    rows: usize,
    m: usize,
    l: usize,
) -> i32 {
    let result = std::panic::catch_unwind(|| {
        let data_slice = unsafe { std::slice::from_raw_parts(data, rows * m) };
        let cw = RsCode::<Q>::new(m, l).encode_table(data_slice, rows);
        let out_slice = unsafe { std::slice::from_raw_parts_mut(out, rows * l) };
        out_slice.copy_from_slice(&cw);
    });
    if result.is_err() { -1 } else { 0 }
}

/// Return Q so callers can read it without hard-coding.
#[no_mangle]
pub extern "C" fn das_modulus() -> u64 { Q }
