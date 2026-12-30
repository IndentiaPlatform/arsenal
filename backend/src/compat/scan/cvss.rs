//! CVSS base scores from vectors (plan task 3.1): v2 and v3.x, pure.
//!
//! The advisory feeds give vectors; Xray shows `<score>/<vector>`. The
//! formulas are the published FIRST specifications (CVSS v2 guide section
//! 3.2.1, CVSS v3.1 specification section 7.1 with its `Roundup`). A v4
//! vector is only carried, never scored here.

/// The `CVSS:2.0/` prefix Xray shows on a v2 vector.
pub const V2_PREFIX: &str = "CVSS:2.0/";

/// The metrics of a vector, `AV:N/AC:L/...` (an optional `CVSS:x.y/`
/// prefix and enclosing parentheses are skipped).
fn metrics(vector: &str) -> Vec<(&str, &str)> {
    vector
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(')')
        .split('/')
        .filter(|part| !part.starts_with("CVSS:"))
        .filter_map(|part| part.split_once(':'))
        .collect()
}

fn metric<'a>(m: &[(&'a str, &'a str)], key: &str) -> Option<&'a str> {
    m.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

/// A v2 vector with the `CVSS:2.0/` prefix Xray shows (a bare NVD vector
/// gains it; parentheses are dropped).
pub fn v2_vector(vector: &str) -> String {
    let bare = vector
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(')')
        .trim_start_matches(V2_PREFIX);
    format!("{V2_PREFIX}{bare}")
}

/// Round to one decimal, half away from zero (the v2 `round_to_1_decimal`).
fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// The CVSS v2 base score of `vector`; `None` when a base metric is missing
/// or unknown.
pub fn v2_score(vector: &str) -> Option<f64> {
    let m = metrics(vector);
    let av = match metric(&m, "AV")? {
        "L" => 0.395,
        "A" => 0.646,
        "N" => 1.0,
        _ => return None,
    };
    let ac = match metric(&m, "AC")? {
        "H" => 0.35,
        "M" => 0.61,
        "L" => 0.71,
        _ => return None,
    };
    let au = match metric(&m, "Au")? {
        "M" => 0.45,
        "S" => 0.56,
        "N" => 0.704,
        _ => return None,
    };
    let cia = |k: &str| -> Option<f64> {
        Some(match metric(&m, k)? {
            "N" => 0.0,
            "P" => 0.275,
            "C" => 0.660,
            _ => return None,
        })
    };
    let (c, i, a) = (cia("C")?, cia("I")?, cia("A")?);
    let impact = 10.41 * (1.0 - (1.0 - c) * (1.0 - i) * (1.0 - a));
    let exploitability = 20.0 * av * ac * au;
    let f = if impact == 0.0 { 0.0 } else { 1.176 };
    Some(round1(((0.6 * impact) + (0.4 * exploitability) - 1.5) * f))
}

/// The v3.1 `Roundup`: the smallest one-decimal number not below `x`,
/// computed on integers so `4.000000001` does not become `4.1`.
fn roundup(x: f64) -> f64 {
    let int_input = (x * 100_000.0).round() as i64;
    if int_input % 10_000 == 0 {
        int_input as f64 / 100_000.0
    } else {
        ((int_input / 10_000) + 1) as f64 / 10.0
    }
}

/// The CVSS v3.x base score of `vector`; `None` when a base metric is
/// missing or unknown.
pub fn v3_score(vector: &str) -> Option<f64> {
    let m = metrics(vector);
    let changed = match metric(&m, "S")? {
        "U" => false,
        "C" => true,
        _ => return None,
    };
    let av = match metric(&m, "AV")? {
        "N" => 0.85,
        "A" => 0.62,
        "L" => 0.55,
        "P" => 0.2,
        _ => return None,
    };
    let ac = match metric(&m, "AC")? {
        "L" => 0.77,
        "H" => 0.44,
        _ => return None,
    };
    let pr = match (metric(&m, "PR")?, changed) {
        ("N", _) => 0.85,
        ("L", false) => 0.62,
        ("L", true) => 0.68,
        ("H", false) => 0.27,
        ("H", true) => 0.5,
        _ => return None,
    };
    let ui = match metric(&m, "UI")? {
        "N" => 0.85,
        "R" => 0.62,
        _ => return None,
    };
    let cia = |k: &str| -> Option<f64> {
        Some(match metric(&m, k)? {
            "H" => 0.56,
            "L" => 0.22,
            "N" => 0.0,
            _ => return None,
        })
    };
    let (c, i, a) = (cia("C")?, cia("I")?, cia("A")?);
    let iss = 1.0 - (1.0 - c) * (1.0 - i) * (1.0 - a);
    let impact = if changed {
        7.52 * (iss - 0.029) - 3.25 * (iss - 0.02).powi(15)
    } else {
        6.42 * iss
    };
    if impact <= 0.0 {
        return Some(0.0);
    }
    let exploitability = 8.22 * av * ac * pr * ui;
    Some(if changed {
        roundup((1.08 * (impact + exploitability)).min(10.0))
    } else {
        roundup((impact + exploitability).min(10.0))
    })
}

/// Xray's `cvss_v2`/`cvss_v3` wire form: `<score>/<vector>`, or the vector
/// alone when it cannot be scored.
pub fn wire(score: Option<f64>, vector: &str) -> String {
    match score {
        Some(s) => format!("{s:.1}/{vector}"),
        None => vector.to_string(),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v3_scores_match_published_nvd_scores() {
        // CVE-2020-8203 (lodash): 7.4 HIGH.
        assert_eq!(
            v3_score("CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:N/I:H/A:H"),
            Some(7.4)
        );
        // CVE-2021-44228 (log4shell): 10.0, scope changed.
        assert_eq!(
            v3_score("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:C/C:H/I:H/A:H"),
            Some(10.0)
        );
        // CVE-2020-28500 (lodash ReDoS): 5.3.
        assert_eq!(
            v3_score("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:N/I:N/A:L"),
            Some(5.3)
        );
        // CVE-2021-23337 (lodash command injection): 7.2, PR:H.
        assert_eq!(
            v3_score("CVSS:3.1/AV:N/AC:L/PR:H/UI:N/S:U/C:H/I:H/A:H"),
            Some(7.2)
        );
        // A scope-changed PR:L vector: CVE-2019-11358 (jQuery) 6.1.
        assert_eq!(
            v3_score("CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:C/C:L/I:L/A:N"),
            Some(6.1)
        );
        assert_eq!(
            v3_score("CVSS:3.0/AV:L/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H"),
            Some(8.8)
        );
        // No impact at all is 0.0.
        assert_eq!(
            v3_score("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:N/I:N/A:N"),
            Some(0.0)
        );
    }

    #[test]
    fn v2_scores_match_published_nvd_scores() {
        // CVE-2020-8203: 5.8.
        assert_eq!(v2_score("AV:N/AC:M/Au:N/C:N/I:P/A:P"), Some(5.8));
        // CVE-2015-7501 (commons-collections): 7.5.
        assert_eq!(v2_score("CVSS:2.0/AV:N/AC:L/Au:N/C:P/I:P/A:P"), Some(7.5));
        // CVE-2021-44228: 9.3.
        assert_eq!(v2_score("(AV:N/AC:M/Au:N/C:C/I:C/A:C)"), Some(9.3));
        assert_eq!(v2_score("AV:N/AC:L/Au:N/C:N/I:N/A:N"), Some(0.0));
    }

    #[test]
    fn broken_vectors_have_no_score() {
        assert_eq!(v3_score(""), None);
        assert_eq!(v3_score("CVSS:3.1/AV:N/AC:L"), None);
        assert_eq!(
            v3_score("CVSS:3.1/AV:X/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"),
            None
        );
        assert_eq!(
            v3_score("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:Q/C:H/I:H/A:H"),
            None
        );
        assert_eq!(v2_score("AV:N/AC:L/Au:N/C:P/I:P"), None);
        assert_eq!(v2_score("AV:Q/AC:L/Au:N/C:P/I:P/A:P"), None);
    }

    #[test]
    fn roundup_keeps_exact_tenths() {
        assert_eq!(roundup(4.0), 4.0);
        assert_eq!(roundup(4.000_000_1), 4.0);
        assert_eq!(roundup(4.02), 4.1);
    }

    #[test]
    fn v2_vectors_carry_the_prefix_once() {
        assert_eq!(
            v2_vector("AV:N/AC:M/Au:N/C:N/I:P/A:P"),
            "CVSS:2.0/AV:N/AC:M/Au:N/C:N/I:P/A:P"
        );
        assert_eq!(
            v2_vector("(CVSS:2.0/AV:N/AC:L/Au:N/C:P/I:P/A:P)"),
            "CVSS:2.0/AV:N/AC:L/Au:N/C:P/I:P/A:P"
        );
    }

    #[test]
    fn wire_form_is_score_slash_vector() {
        assert_eq!(wire(Some(7.4), "CVSS:3.1/AV:N"), "7.4/CVSS:3.1/AV:N");
        assert_eq!(wire(Some(10.0), "v"), "10.0/v");
        assert_eq!(wire(None, "CVSS:4.0/AV:N"), "CVSS:4.0/AV:N");
    }
}
