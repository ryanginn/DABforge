//! Complete EBU Latin based repertoire (ETSI TS 101 756 table 1), the charset of DLS and MOT names.

/// Characters of codes 0x01..=0xFF.
const EBU_LATIN: [char; 255] = [
    'Ę', 'Į', 'Ų', 'Ă', 'Ė', 'Ď', 'Ș', 'Ț', 'Ċ', '\n', '\u{0B}', 'Ġ', 'Ĺ', 'Ż', 'Ń', //
    'ą', 'ę', 'į', 'ų', 'ă', 'ė', 'ď', 'ș', 'ț', 'ċ', 'Ň', 'Ě', 'ġ', 'ĺ', 'ż', '\u{82}', //
    ' ', '!', '"', '#', 'ł', '%', '&', '\'', '(', ')', '*', '+', ',', '-', '.', '/', //
    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', ':', ';', '<', '=', '>', '?', //
    '@', 'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J', 'K', 'L', 'M', 'N', 'O', //
    'P', 'Q', 'R', 'S', 'T', 'U', 'V', 'W', 'X', 'Y', 'Z', '[', 'Ů', ']', 'Ł', '_', //
    'Ą', 'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n', 'o', //
    'p', 'q', 'r', 's', 't', 'u', 'v', 'w', 'x', 'y', 'z', '«', 'ů', '»', 'Ľ', 'Ħ', //
    'á', 'à', 'é', 'è', 'í', 'ì', 'ó', 'ò', 'ú', 'ù', 'Ñ', 'Ç', 'Ş', 'ß', '¡', 'Ÿ', //
    'â', 'ä', 'ê', 'ë', 'î', 'ï', 'ô', 'ö', 'û', 'ü', 'ñ', 'ç', 'ş', 'ğ', 'ı', 'ÿ', //
    'Ķ', 'Ņ', '©', 'Ģ', 'Ğ', 'ě', 'ň', 'ő', 'Ő', '€', '£', '$', 'Ā', 'Ē', 'Ī', 'Ū', //
    'ķ', 'ņ', 'Ļ', 'ģ', 'ļ', 'İ', 'ń', 'ű', 'Ű', '¿', 'ľ', '°', 'ā', 'ē', 'ī', 'ū', //
    'Á', 'À', 'É', 'È', 'Í', 'Ì', 'Ó', 'Ò', 'Ú', 'Ù', 'Ř', 'Č', 'Š', 'Ž', 'Ð', 'Ŀ', //
    'Â', 'Ä', 'Ê', 'Ë', 'Î', 'Ï', 'Ô', 'Ö', 'Û', 'Ü', 'ř', 'č', 'š', 'ž', 'đ', 'ŀ', //
    'Ã', 'Å', 'Æ', 'Œ', 'ŷ', 'Ý', 'Õ', 'Ø', 'Þ', 'Ŋ', 'Ŕ', 'Ć', 'Ś', 'Ź', 'Ť', 'ð', //
    'ã', 'å', 'æ', 'œ', 'ŵ', 'ý', 'õ', 'ø', 'þ', 'ŋ', 'ŕ', 'ć', 'ś', 'ź', 'ť', 'ħ',
];

/// One character in EBU Latin; characters it does not have become a near one or '?'.
pub fn ebu_char(c: char) -> u8 {
    if let Some(i) = EBU_LATIN.iter().position(|&x| x == c) {
        return (i + 1) as u8;
    }
    let near = match c {
        '\u{2018}' | '\u{2019}' | '`' | '´' => '\'',
        '\u{201C}' | '\u{201D}' | '\u{201E}' => '"',
        '\u{2013}' | '\u{2014}' | '\u{2212}' => '-',
        '\u{2026}' => '.',
        '\u{A0}' | '\t' => ' ',
        '\r' => '\n',
        _ => '?',
    };
    EBU_LATIN.iter().position(|&x| x == near).map(|i| (i + 1) as u8).unwrap_or(b'?')
}

pub fn to_ebu_latin(s: &str) -> Vec<u8> {
    s.chars().map(ebu_char).collect()
}

pub fn from_ebu_latin(b: &[u8]) -> String {
    b.iter().filter(|&&x| x != 0).map(|&x| EBU_LATIN[usize::from(x) - 1]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polish_letters_round_trip() {
        let s = "Zażółć gęślą jaźń ŁÓDŹ Ćma";
        let b = to_ebu_latin(s);
        assert_eq!(b.len(), s.chars().count());
        assert_eq!(from_ebu_latin(&b), s);
        assert_eq!(to_ebu_latin("A–B"), b"A-B");
    }
}
