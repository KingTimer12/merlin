//! Phone number / JID parsing.

use super::WaError;
use whatsapp_rust::Jid;

const USER_SERVER: &str = "@s.whatsapp.net";

pub fn digits(s: &str) -> String {
    s.chars().filter(char::is_ascii_digit).collect()
}

/// Accepts a full JID (`…@g.us`, `…@s.whatsapp.net`) or a phone number in any
/// format; numbers are built into one exact-size allocation.
pub fn to_jid(to: &str) -> Result<Jid, WaError> {
    let bad = || WaError::BadRequest("invalid number".into());
    if to.contains('@') {
        return to.parse().map_err(|_| bad());
    }
    let n = to.bytes().filter(u8::is_ascii_digit).count();
    if n < 8 {
        return Err(bad());
    }
    let mut raw = String::with_capacity(n + USER_SERVER.len());
    raw.extend(to.chars().filter(char::is_ascii_digit));
    raw.push_str(USER_SERVER);
    raw.parse().map_err(|_| bad())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_to_user_jid() {
        assert_eq!(
            to_jid("+55 (11) 99999-9999").unwrap().to_string(),
            "5511999999999@s.whatsapp.net"
        );
    }

    #[test]
    fn short_number_rejected() {
        assert!(to_jid("1234").is_err());
    }

    #[test]
    fn full_jid_passthrough() {
        assert_eq!(
            to_jid("120363000000000000@g.us").unwrap().to_string(),
            "120363000000000000@g.us"
        );
    }
}
