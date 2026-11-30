use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// An identifier written in hex in the config ("0x4ABC", "4ABC"); plain TOML integers are accepted too.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "HexRepr", into = "String")]
pub struct Hex(pub u32);

#[derive(Deserialize)]
#[serde(untagged)]
enum HexRepr {
    Int(i64),
    Text(String),
}

impl TryFrom<HexRepr> for Hex {
    type Error = String;

    fn try_from(r: HexRepr) -> Result<Self, String> {
        match r {
            HexRepr::Int(n) => u32::try_from(n).map(Hex).map_err(|_| format!("{n} is out of range")),
            HexRepr::Text(s) => s.parse(),
        }
    }
}

impl FromStr for Hex {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let t = s.trim();
        let digits = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
        u32::from_str_radix(digits, 16).map(Hex).map_err(|_| format!("'{s}' is not a hex number"))
    }
}

impl From<Hex> for String {
    fn from(h: Hex) -> String {
        h.to_string()
    }
}

impl fmt::Display for Hex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "0x{:X}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_print() {
        assert_eq!("0x4abc".parse::<Hex>(), Ok(Hex(0x4ABC)));
        assert_eq!("4ABC".parse::<Hex>(), Ok(Hex(0x4ABC)));
        assert!("xyz".parse::<Hex>().is_err());
        assert_eq!(Hex(0xE2).to_string(), "0xE2");
    }
}
