//! Whether a leased restack carries a branch's issue context to its rewritten head, and whether the remote holds that head.

/// How the restack moved a branch relative to the start commit that its issue context records.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub enum Movement {
    Unmoved,
    /// The branch moved, but its recorded start commit is still an ancestor of the new head.
    StillCurrent,
    /// The branch moved to a head that no longer contains its recorded start commit.
    Rewritten,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Carry {
    /// The context still holds, so the restack leaves it unchanged.
    Unchanged,
    /// The context moves to the rewritten head.
    Carried,
    /// The context stays at its recorded start commit, and the branch needs a new start.
    Left,
}

/// A rewritten branch carries its context only when that context held before the restack and the restack kept the branch's own change.
#[must_use]
pub const fn carry(movement: Movement, was_current: bool, same_change: bool) -> Carry {
    match (movement, was_current, same_change) {
        (Movement::Unmoved | Movement::StillCurrent, _, _) => Carry::Unchanged,
        (Movement::Rewritten, true, true) => Carry::Carried,
        (Movement::Rewritten, false, _) | (Movement::Rewritten, true, false) => Carry::Left,
    }
}

/// What the remote's head of a stack branch shares with the local branch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub struct RemoteHead {
    /// The remote's head contains the local head.
    pub holds_local: bool,
    /// The local branch contains the remote's head, or contained it before a rewrite.
    pub held_locally: bool,
}

/// Whether the remote lacks the local head, as it does after a refused push.
#[must_use]
pub const fn unpublished(remote: Option<RemoteHead>) -> bool {
    match remote {
        Some(head) => !head.holds_local,
        None => true,
    }
}

/// Whether a push would drop commits that the local branch never held.
/// gh-stack fetches right before its push, so its lease accepts whatever head the remote holds by then.
#[must_use]
pub const fn drops_foreign_commits(remote: Option<RemoteHead>) -> bool {
    matches!(remote, Some(head) if !head.held_locally)
}

#[cfg(any(test, kani))]
mod proofs {
    use super::*;

    pub fn spec_carry(movement: Movement, was_current: bool, same_change: bool) {
        let decided = carry(movement, was_current, same_change);
        assert_eq!(
            decided == Carry::Carried,
            movement == Movement::Rewritten && was_current && same_change
        );
        assert_eq!(decided == Carry::Unchanged, movement != Movement::Rewritten);
        assert_eq!(
            decided == Carry::Left,
            movement == Movement::Rewritten && !(was_current && same_change)
        );
    }

    #[cfg(kani)]
    #[kani::proof]
    fn only_an_unchanged_rewrite_of_a_current_context_carries_it() {
        let movement: Movement = kani::any();
        let was_current: bool = kani::any();
        let same_change: bool = kani::any();
        spec_carry(movement, was_current, same_change);
        let decided = carry(movement, was_current, same_change);
        kani::cover!(decided == Carry::Carried);
        kani::cover!(decided == Carry::Left);
        kani::cover!(decided == Carry::Unchanged);
    }

    pub fn spec_publication(remote: Option<RemoteHead>) {
        let published = remote.is_some_and(|head| head.holds_local);
        assert_eq!(unpublished(remote), !published);
        let replaceable = remote.is_none_or(|head| head.held_locally);
        assert_eq!(drops_foreign_commits(remote), !replaceable);
    }

    #[cfg(kani)]
    #[kani::proof]
    fn a_remote_head_decides_what_it_publishes_and_what_a_push_drops() {
        let remote: Option<RemoteHead> = kani::any();
        spec_publication(remote);
        kani::cover!(unpublished(remote));
        kani::cover!(!unpublished(remote));
        kani::cover!(drops_foreign_commits(remote));
        kani::cover!(!drops_foreign_commits(remote));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_movement_and_fact_meets_the_specification() {
        for movement in [
            Movement::Unmoved,
            Movement::StillCurrent,
            Movement::Rewritten,
        ] {
            for [was_current, same_change] in crate::domain::flags() {
                proofs::spec_carry(movement, was_current, same_change);
            }
        }
    }

    #[test]
    fn every_remote_head_meets_the_publication_specification() {
        proofs::spec_publication(None);
        for [holds_local, held_locally] in crate::domain::flags() {
            proofs::spec_publication(Some(RemoteHead {
                holds_local,
                held_locally,
            }));
        }
    }

    #[test]
    fn a_changed_rewrite_leaves_the_context_behind() {
        assert_eq!(carry(Movement::Rewritten, true, false), Carry::Left);
        assert_eq!(carry(Movement::Rewritten, true, true), Carry::Carried);
    }
}
