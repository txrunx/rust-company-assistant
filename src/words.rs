//! Makes words comparable.

/// Small letters without accents, one for one, so places in the text stay the same.
/// Scans lose most accents, so "Müller" must find "Muller".
pub fn fold(text: &str) -> String {
    text.chars().map(|c| {
        let c = c.to_lowercase().next().unwrap_or(c);
        match c {
            'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'è'..='ë' | 'ē' | 'ę' | 'ě' => 'e',
            'ì'..='ï' | 'ī' | 'ı' => 'i',
            'ñ' | 'ń' | 'ň' => 'n',
            'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
            'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ś' | 'š' | 'ş' | 'ș' | 'ß' => 's',
            'ź' | 'ż' | 'ž' => 'z',
            'ł' => 'l',
            'ğ' => 'g',
            'ț' | 'ť' => 't',
            'ř' => 'r',
            'ď' | 'đ' => 'd',
            c => c,
        }
    }).collect()
}
