use std::cmp::Ordering;

/// Natural, case-insensitive comparison: `file2` sorts before `file10` (SPEC §2.1).
/// Works on lowercase sort keys prepared once per entry.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        match (a.first(), b.first()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let (na, ra) = split_digits(a);
                let (nb, rb) = split_digits(b);
                let ta = trim_zeros(na);
                let tb = trim_zeros(nb);
                let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb)).then_with(|| na.len().cmp(&nb.len()));
                if ord != Ordering::Equal {
                    return ord;
                }
                a = ra;
                b = rb;
            }
            (Some(x), Some(y)) => {
                if x != y {
                    // Compare whole UTF-8 sequences so multi-byte characters order sensibly.
                    let ca = std::str::from_utf8(a).ok().and_then(|s| s.chars().next());
                    let cb = std::str::from_utf8(b).ok().and_then(|s| s.chars().next());
                    return ca.cmp(&cb).then(x.cmp(y));
                }
                a = &a[1..];
                b = &b[1..];
            }
        }
    }
}

fn split_digits(s: &[u8]) -> (&[u8], &[u8]) {
    let end = s.iter().position(|c| !c.is_ascii_digit()).unwrap_or(s.len());
    s.split_at(end)
}

fn trim_zeros(s: &[u8]) -> &[u8] {
    let start = s.iter().position(|c| *c != b'0').unwrap_or(s.len());
    &s[start..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_compare_by_value() {
        let mut v = vec!["file10", "file2", "file1", "file02", "a", "b1c"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, vec!["a", "b1c", "file1", "file2", "file02", "file10"]);
    }

    #[test]
    fn non_ascii_does_not_panic() {
        let mut v = ["žluť", "zebra", "émile", "e"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v[0], "e");
    }

    #[test]
    fn long_numbers() {
        assert_eq!(natural_cmp("v99999999999999999999999", "v100000000000000000000000"), Ordering::Less);
    }
}
