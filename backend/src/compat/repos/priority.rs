//! Virtual priority resolution (REQ-AF-REPOS-011).
//!
//! A member with `priorityResolution` = `true` is consulted before the
//! others, whatever its place in the virtual's `repositories` list. The list
//! itself is stored and reported as sent (the native `priority` column keeps
//! list order); only the read walk is reordered, by [`effective_order`].

/// The resolution order of a virtual's direct members: members flagged by
/// `prioritized` first, then the rest, each group in list order (stable).
/// The flag is `true` when the order differs from the list order.
pub fn effective_order<T>(members: Vec<T>, prioritized: impl Fn(&T) -> bool) -> (Vec<T>, bool) {
    let flags: Vec<bool> = members.iter().map(&prioritized).collect();
    // Reordered iff some unflagged member comes before a flagged one.
    let reordered = flags
        .iter()
        .position(|f| !f)
        .is_some_and(|first_plain| flags[first_plain..].iter().any(|f| *f));
    if !reordered {
        return (members, false);
    }
    let mut front = Vec::with_capacity(members.len());
    let mut back = Vec::new();
    for (member, flagged) in members.into_iter().zip(flags) {
        if flagged {
            front.push(member);
        } else {
            back.push(member);
        }
    }
    front.extend(back);
    (front, true)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn order(list: &[(&'static str, bool)]) -> (Vec<&'static str>, bool) {
        let (ordered, changed) = effective_order(list.to_vec(), |(_, p)| *p);
        (ordered.into_iter().map(|(k, _)| k).collect(), changed)
    }

    #[test]
    fn prioritized_members_come_first_in_list_order() {
        assert_eq!(
            order(&[("a", false), ("b", true), ("c", false), ("d", true)]),
            (vec!["b", "d", "a", "c"], true)
        );
    }

    #[test]
    fn list_order_kept_when_already_prioritized_first() {
        assert_eq!(
            order(&[("a", true), ("b", false), ("c", false)]),
            (vec!["a", "b", "c"], false)
        );
        assert_eq!(
            order(&[("a", false), ("b", false)]),
            (vec!["a", "b"], false)
        );
        assert_eq!(order(&[("a", true), ("b", true)]), (vec!["a", "b"], false));
        assert_eq!(order(&[]), (vec![], false));
    }
}
