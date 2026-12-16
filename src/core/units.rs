//! Safe unit conversions between TRU coin denominations and atomic units.
//! Canonical conversion: 1 TRU = 100,000,000 atoms (8 decimal places).
//! Prevents floating-point NaN, infinite values, negative amounts, and arithmetic overflow.

pub const ATOMS_PER_TRU: u64 = 100_000_000;
pub const ATOMS_PER_TRU_F64: f64 = 100_000_000.0;

pub const ATOMICS_PER_USDC: u64 = 1_000_000;
pub const ATOMICS_PER_USDC_F64: f64 = 1_000_000.0;

pub const LAMPORTS_PER_SOL: u64 = 1_000_000_000;
pub const LAMPORTS_PER_SOL_F64: f64 = 1_000_000_000.0;

pub const WEI_PER_ETH: u128 = 1_000_000_000_000_000_000;
pub const WEI_PER_ETH_F64: f64 = 1_000_000_000_000_000_000.0;

const TWO_POW_64_F64: f64 = 18_446_744_073_709_551_616.0;
#[allow(dead_code)]
const TWO_POW_128_F64: f64 = 340_282_366_920_938_463_463_374_607_431_768_211_456.0;

fn float_to_u64_scaled(amount: f64, scale: f64, neg_err: &str, max_err: &str, nonfin_err: &str, range_err: &str) -> Result<u64, String> {
    if !amount.is_finite() {
        return Err(nonfin_err.to_string());
    }
    if amount < 0.0 {
        return Err(neg_err.to_string());
    }
    let scaled_f = (amount * scale).round();
    if !(0.0..TWO_POW_64_F64).contains(&scaled_f) {
        return Err(max_err.to_string());
    }
    if !scaled_f.is_finite() {
        return Err(range_err.to_string());
    }
    Ok(scaled_f as u64)
}

/// Safely converts a floating-point TRU amount into exact integer atoms.
/// Returns an error if the amount is NaN, infinite, negative, or exceeds maximum supported TRU supply.
pub fn tru_to_atoms(amount_tru: f64) -> Result<u64, String> {
    float_to_u64_scaled(
        amount_tru,
        ATOMS_PER_TRU_F64,
        "Amount cannot be negative",
        "Amount exceeds maximum supported TRU supply",
        "Amount is not a finite number",
        "Converted atoms out of range",
    )
}

/// Converts exact integer atoms into human-readable TRU float for display/logging.
pub fn atoms_to_tru(atoms: u64) -> f64 {
    atoms as f64 / ATOMS_PER_TRU_F64
}

/// Safely converts a floating-point USDC amount into exact atomic integer units (6 decimals).
pub fn usdc_to_atomic(amount_usdc: f64) -> Result<u64, String> {
    float_to_u64_scaled(
        amount_usdc,
        ATOMICS_PER_USDC_F64,
        "USDC amount cannot be negative",
        "USDC amount exceeds maximum supported supply",
        "USDC amount is not a finite number",
        "Converted USDC atomic units out of range",
    )
}

/// Converts exact USDC atomic units into human-readable USDC float.
pub fn atomic_to_usdc(atomic: u64) -> f64 {
    atomic as f64 / ATOMICS_PER_USDC_F64
}

/// Safely converts a floating-point SOL amount into exact integer lamports (9 decimals).
pub fn sol_to_lamports(amount_sol: f64) -> Result<u64, String> {
    float_to_u64_scaled(
        amount_sol,
        LAMPORTS_PER_SOL_F64,
        "SOL amount cannot be negative",
        "SOL amount exceeds maximum supported supply",
        "SOL amount is not a finite number",
        "Converted SOL lamports out of range",
    )
}

/// Converts exact lamports into human-readable SOL float.
pub fn lamports_to_sol(lamports: u64) -> f64 {
    lamports as f64 / LAMPORTS_PER_SOL_F64
}

/// Safely converts an ETH amount string into exact integer wei (18 decimals) without floating-point precision loss.
pub fn eth_str_to_wei(amount_str: &str) -> Result<u128, String> {
    let clean = amount_str.trim();
    if clean.is_empty() {
        return Err("ETH amount string is empty".to_string());
    }
    let parts: Vec<&str> = clean.split('.').collect();
    if parts.len() > 2 {
        return Err("Invalid ETH amount format".to_string());
    }
    if parts[0].is_empty() || !parts[0].bytes().all(|b| b.is_ascii_digit()) {
        return Err("Invalid whole part: only ASCII digits allowed".to_string());
    }
    let whole: u128 = parts[0]
        .parse()
        .map_err(|e| format!("Invalid whole part: {}", e))?;
    let mut frac_str = if parts.len() == 2 {
        if parts[1].is_empty() || !parts[1].bytes().all(|b| b.is_ascii_digit()) {
            return Err("Invalid fraction part: only ASCII digits allowed".to_string());
        }
        parts[1].to_string()
    } else {
        String::new()
    };
    if frac_str.len() > 18 {
        frac_str.truncate(18);
    } else {
        while frac_str.len() < 18 {
            frac_str.push('0');
        }
    }
    let frac: u128 = if frac_str.is_empty() {
        0
    } else {
        frac_str
            .parse()
            .map_err(|e| format!("Invalid fraction part: {}", e))?
    };
    whole
        .checked_mul(1_000_000_000_000_000_000u128)
        .and_then(|w| w.checked_add(frac))
        .ok_or_else(|| "ETH amount exceeds maximum u128".to_string())
}

/// Safely converts a floating-point ETH amount into exact integer wei (18 decimals).
pub fn eth_to_wei(amount_eth: f64) -> Result<u128, String> {
    if !amount_eth.is_finite() {
        return Err("ETH amount is not a finite number".to_string());
    }
    if amount_eth < 0.0 {
        return Err("ETH amount cannot be negative".to_string());
    }
    if amount_eth == 0.0 {
        return Ok(0);
    }
    let formatted = format!("{:.18}", amount_eth);
    eth_str_to_wei(&formatted)
}

/// Converts exact wei into human-readable ETH float.
pub fn wei_to_eth(wei: u128) -> f64 {
    wei as f64 / WEI_PER_ETH_F64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tru_to_atoms_canonical_conversions() {
        assert_eq!(tru_to_atoms(1.0).unwrap(), 100_000_000);
        assert_eq!(tru_to_atoms(0.00000001).unwrap(), 1);
        assert_eq!(tru_to_atoms(0.5).unwrap(), 50_000_000);
        assert_eq!(tru_to_atoms(12.3456789).unwrap(), 1_234_567_890);
        assert_eq!(tru_to_atoms(0.0).unwrap(), 0);
    }

    #[test]
    fn test_tru_to_atoms_rejects_invalid_floats() {
        assert!(tru_to_atoms(f64::NAN).is_err());
        assert!(tru_to_atoms(f64::INFINITY).is_err());
        assert!(tru_to_atoms(f64::NEG_INFINITY).is_err());
        assert!(tru_to_atoms(-1.0).is_err());
        assert!(tru_to_atoms(-0.00000001).is_err());
    }

    #[test]
    fn test_atoms_to_tru_canonical() {
        assert_eq!(atoms_to_tru(100_000_000), 1.0);
        assert_eq!(atoms_to_tru(50_000_000), 0.5);
        assert_eq!(atoms_to_tru(1), 0.00000001);
    }

    #[test]
    fn test_usdc_and_sol_unit_conversions() {
        assert_eq!(usdc_to_atomic(1.0).unwrap(), 1_000_000);
        assert_eq!(usdc_to_atomic(0.000001).unwrap(), 1);
        assert_eq!(atomic_to_usdc(1_000_000), 1.0);
        assert!(usdc_to_atomic(-1.0).is_err());
        assert!(usdc_to_atomic(f64::NAN).is_err());

        assert_eq!(sol_to_lamports(1.0).unwrap(), 1_000_000_000);
        assert_eq!(sol_to_lamports(0.000000001).unwrap(), 1);
        assert_eq!(lamports_to_sol(1_000_000_000), 1.0);
        assert!(sol_to_lamports(-1.0).is_err());
        assert!(sol_to_lamports(f64::NAN).is_err());

        assert_eq!(eth_to_wei(1.0).unwrap(), 1_000_000_000_000_000_000);
        assert_eq!(eth_to_wei(0.000000000000000001).unwrap(), 1);
        assert_eq!(wei_to_eth(1_000_000_000_000_000_000), 1.0);
        assert!(eth_to_wei(-1.0).is_err());
        assert!(eth_to_wei(f64::NAN).is_err());
    }

    #[test]
    fn test_u64_boundary_and_wei_overflow_rejected() {
        assert!(tru_to_atoms(184467440738.0).is_err());
        assert!(usdc_to_atomic(18446744073710.0).is_err());
        assert!(sol_to_lamports(18446744074.0).is_err());
        assert!(eth_to_wei(3.5e20).is_err());
    }

    #[test]
    fn test_eth_str_to_wei_strict_digits_and_negative_zero() {
        assert_eq!(eth_to_wei(-0.0).unwrap(), 0);
        assert!(eth_str_to_wei("+1.5").is_err());
        assert!(eth_str_to_wei("1.+5").is_err());
        assert!(eth_str_to_wei("1.").is_err());
        assert!(eth_str_to_wei(".5").is_err());
        assert_eq!(eth_str_to_wei("1.5").unwrap(), 1_500_000_000_000_000_000);
    }
}

