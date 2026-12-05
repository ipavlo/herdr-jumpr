/// Prefix-free single/multi-key hint generator and matcher.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchResult {
    Exact(usize),
    Prefix(Vec<usize>),
    NoMatch,
}

/// Assigns `count` prefix-free hint strings using `alphabet`.
///
/// - When `count <= alphabet.len()`, every item gets a single-character hint (`a`, `b`, `c`, ...).
/// - When `count > alphabet.len()`, tail keys are expanded into 2-key (or 3-key) prefix-free codes,
///   preserving the maximum number of single-key hints for the topmost items.
pub fn assign_hints(count: usize, alphabet: &[char]) -> Vec<String> {
    if count == 0 || alphabet.is_empty() {
        return Vec::new();
    }
    if alphabet.len() == 1 {
        return vec![alphabet[0].to_string(); count.min(1)];
    }

    let mut leaves: Vec<Vec<usize>> = (0..alphabet.len()).map(|i| vec![i]).collect();

    while leaves.len() < count {
        // Find the last leaf with minimum length so earliest items stay 1-key as long as possible.
        let min_len = leaves.iter().map(|l| l.len()).min().unwrap_or(1);
        let expand_idx = leaves
            .iter()
            .rposition(|l| l.len() == min_len)
            .expect("non-empty leaves");

        let prefix = leaves.remove(expand_idx);
        for k in 0..alphabet.len() {
            let mut child = prefix.clone();
            child.push(k);
            leaves.push(child);
        }
    }

    // Order shortest hints first, then by alphabet position for intuitive reading order.
    leaves.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
    leaves.truncate(count);

    leaves
        .into_iter()
        .map(|indices| indices.into_iter().map(|i| alphabet[i]).collect())
        .collect()
}

/// Matches a typed `prefix` against assigned `hints`.
pub fn match_prefix(hints: &[String], prefix: &str) -> MatchResult {
    if prefix.is_empty() {
        return MatchResult::Prefix((0..hints.len()).collect());
    }
    let mut partial = Vec::new();
    for (idx, hint) in hints.iter().enumerate() {
        if hint == prefix {
            return MatchResult::Exact(idx);
        }
        if hint.starts_with(prefix) {
            partial.push(idx);
        }
    }
    if partial.is_empty() {
        MatchResult::NoMatch
    } else {
        MatchResult::Prefix(partial)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha() -> Vec<char> {
        "abcdefghijklmnopqrstuvwxyz".chars().collect()
    }

    #[test]
    fn single_key_when_within_alphabet() {
        let hints = assign_hints(5, &alpha());
        assert_eq!(hints, vec!["a", "b", "c", "d", "e"]);
    }

    #[test]
    fn exact_alphabet_boundary() {
        let hints = assign_hints(26, &alpha());
        assert_eq!(hints.len(), 26);
        assert_eq!(hints[0], "a");
        assert_eq!(hints[25], "z");
    }

    #[test]
    fn prefix_free_when_exceeding_alphabet() {
        let small = vec!['a', 'b', 'c', 'd'];
        for count in [5, 6, 7, 10, 16, 17, 30] {
            let hints = assign_hints(count, &small);
            assert_eq!(hints.len(), count);
            for (i, h1) in hints.iter().enumerate() {
                for (j, h2) in hints.iter().enumerate() {
                    if i != j {
                        assert!(
                            !h2.starts_with(h1.as_str()),
                            "hint '{}' is a prefix of '{}' (count={})",
                            h1,
                            h2,
                            count
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn preserves_single_key_hints_at_front() {
        let hints = assign_hints(30, &alpha());
        // 26 - 1 = 25 single keys (a..y) + 5 two-key hints (za..ze) = 30
        assert_eq!(hints[0], "a");
        assert_eq!(hints[24], "y");
        assert_eq!(hints[25], "za");
        assert_eq!(hints[29], "ze");
    }

    #[test]
    fn progressive_prefix_matching() {
        let hints = assign_hints(30, &alpha());
        assert_eq!(match_prefix(&hints, "a"), MatchResult::Exact(0));
        assert_eq!(
            match_prefix(&hints, "z"),
            MatchResult::Prefix(vec![25, 26, 27, 28, 29])
        );
        assert_eq!(match_prefix(&hints, "zc"), MatchResult::Exact(27));
        assert_eq!(match_prefix(&hints, "zz"), MatchResult::NoMatch);
    }
}
