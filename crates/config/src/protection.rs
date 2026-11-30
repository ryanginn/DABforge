use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Profile {
    EepA,
    EepB,
    Uep,
}

/// Protection of a sub-channel, written "1-A".."4-A", "1-B".."4-B" (EEP) or "UEP-1".."UEP-5".
/// Level 1 is the strongest protection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Protection {
    pub profile: Profile,
    pub level: u8,
}

impl Protection {
    pub fn new(profile: Profile, level: u8) -> Result<Self, String> {
        let max = if profile == Profile::Uep { 5 } else { 4 };
        if (1..=max).contains(&level) {
            Ok(Self { profile, level })
        } else {
            Err(format!("protection level {level} is not valid for {profile:?} (1..{max})"))
        }
    }
}

impl fmt::Display for Protection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.profile {
            Profile::EepA => write!(f, "{}-A", self.level),
            Profile::EepB => write!(f, "{}-B", self.level),
            Profile::Uep => write!(f, "UEP-{}", self.level),
        }
    }
}

impl FromStr for Protection {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let t = s.trim().to_ascii_uppercase();
        let bad = || format!("'{s}' is not a protection (use 1-A..4-A, 1-B..4-B or UEP-1..UEP-5)");
        if let Some(level) = t.strip_prefix("UEP-") {
            return Self::new(Profile::Uep, level.parse().map_err(|_| bad())?);
        }
        let (level, profile) = t.split_once('-').ok_or_else(bad)?;
        let profile = match profile {
            "A" => Profile::EepA,
            "B" => Profile::EepB,
            _ => return Err(bad()),
        };
        Self::new(profile, level.parse().map_err(|_| bad())?)
    }
}

impl TryFrom<String> for Protection {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        s.parse()
    }
}

impl From<Protection> for String {
    fn from(p: Protection) -> String {
        p.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_print() {
        for s in ["1-A", "4-A", "2-B", "UEP-5"] {
            assert_eq!(s.parse::<Protection>().unwrap().to_string(), s);
        }
        assert_eq!("3-a".parse::<Protection>().unwrap().to_string(), "3-A");
        assert!("5-A".parse::<Protection>().is_err());
        assert!("UEP-0".parse::<Protection>().is_err());
        assert!("EEP".parse::<Protection>().is_err());
    }
}
